//! iPhoneMagic — pure-Rust Debian Linux iOS device manager
//!
//! Clean-room reimplementation of a Windows iOS manager, by analyzing
//! dumped PE32 binaries and registry artifacts.
//!
//! ## Quick start
//! ```bash
//! cargo run -- devices                    # list visible devices
//! cargo run -- ls /DCIM --device <UDID>   # browse device tree (MUSIC on Linux needs `afc` feature)
//! cargo run -- pull /DCIM/100APPLE/IMG_0001.JPG /tmp/ --device <UDID>
//! ```

use anyhow::{Context as _, Result};

use std::path::PathBuf;

use structopt::StructOpt;

use ios_core::ConnectedDevice;

use iphonemagic::{afc, itunes_cdb};

#[derive(Debug, StructOpt)]
#[structopt(name = "iphonemagic", about = "Pure-Rust iOS file manager for Debian Linux", version = env!("CARGO_PKG_VERSION"))]
struct Cli {
    #[structopt(subcommand)]
    cmd: Command,
}

#[derive(Debug, StructOpt)]
enum Command {
    /// List connected iOS devices (basic info)
    #[structopt(name = "devices")]
    Devices,
    /// クBrowse a device filesystem via AFC
    #[structopt(name = "ls")]
    Ls {
        /// UDID of the device (must be paired/trusted). If omitted across
        /// `devices` → set `--device` explicitly.
        #[structopt(long, short = "d")]
        device: Option<String>,
        /// Device path to list (e.g. `/DCIM`)
        #[structopt(default_value = "/DCIM")]
        path: String,
    },
    /// Pull a file from the device to local disk
    #[structopt(name = "pull")]
    Pull {
        #[structopt(long, short = "d")]
        device: Option<String>,
        /// Device path to read from
        remote: String,
        /// Destination path on local disk (optional; will use the file name)
        #[structopt(long, short = "o", default_value = ".")]
        local: PathBuf,
    },
    /// Push a local file into the device
    #[structopt(name = "push")]
    Push {
        #[structopt(long, short = "d")]
        device: Option<String>,
        /// Local file to send
        local: std::path::PathBuf,
        /// Device path to write to (must include filename)
        remote: String,
    },
    /// Inspect the iTunesCDB on the device (read-only)
    #[structopt(name = "cdb-info")]
    CdbInfo {
        #[structopt(long, short = "d")]
        device: Option<String>,
    },
    /// List every song in the device media library (reads SQLite — needs songs feature knowledge of iOS 27 schema)
    #[structopt(name = "songs")]
    Songs {
        #[structopt(long, short = "d")]
        device: Option<String>,
    },
    /// Push media onto the device via AFC (no sqlitedb updates yet — just the file copy)
    #[structopt(name = "import-media")]
    ImportMedia {
        #[structopt(long, short = "d")]
        device: Option<String>,
        /// Local audio file path (.mp3 .m4a etc.)
        local_file: std::path::PathBuf,
    },
    /// Stage a NEW track insert into a staged copy of MediaLibrary.sqlitedb (iOS 27 schema)
    /// and immediately re-read it to validate the insert. No device write.
    #[structopt(name = "sync-test")]
    SyncTest {
        /// Path to a staged MediaLibrary.sqlitedb copy (we never touch the live DB)
        staged_db: std::path::PathBuf,
        /// Title for the synthetic track
        title: String,
        /// Existing album_pid to use
        #[structopt(long)]
        album_pid: i64,
        /// Existing item_artist_pid to use
        #[structopt(long)]
        artist_pid: i64,
        /// Existing album_artist_pid to use
        #[structopt(long)]
        album_artist_pid: i64,
        /// Existing genre_id to use
        #[structopt(long)]
        genre_id: i64,
    },
    /// Pull the live library, normalize it in a staged copy, and emit the
    /// full catalog (tracks+albums+artists with playback state) as JSON.
    #[structopt(name = "catalog")]
    Catalog {
        /// Target device UDID (optional; required if more than one device visible)
        #[structopt(short, long)]
        device: Option<String>,
        /// Directory to stage the pulled DB into (default: /tmp/iphonemagic-catalog)
        #[structopt(long, default_value = "/tmp/iphonemagic-catalog")]
        stage_dir: std::path::PathBuf,
    },
    /// Export one track from the device by its sync_id.
    #[structopt(name = "export")]
    Export {
        /// Target device UDID (optional; required if more than one device visible)
        #[structopt(short, long)]
        device: Option<String>,
        /// rustunes sync_id of the track (see `catalog`)
        #[structopt(long)]
        sync_id: u64,
        /// Directory to write the exported file into
        #[structopt(short, long, default_value = ".")]
        out: std::path::PathBuf,
        /// Stage directory
        #[structopt(long, default_value = "/tmp/iphonemagic-catalog")]
        stage_dir: std::path::PathBuf,
    },
    /// Launch the minimal GUI shell
    #[structopt(name = "gui")]
    Gui,
    /// Normalize a staged MediaLibrary.sqlitedb: backfill dangling album->artist
    /// joins so the strict catalogue gate (rustunes reader) accepts it.
    #[structopt(name = "normalize")]
    Normalize {
        /// Path to a staged MediaLibrary.sqlitedb copy (we never touch the live DB)
        staged_db: std::path::PathBuf,
    },
}

async fn get_connected_device(device_udid: Option<&str>) -> Result<ConnectedDevice> {
    let devices = ios_core::list_devices().await
        .with_context(|| format!(
            "usbmuxd list failed — tool not running on this system ({})? Start it with `systemctl start weboxd`",
            std::process::id()
        ))?;
    let target = if let Some(udid) = device_udid {
        devices.iter().find(|d| d.udid == udid).cloned()
    } else if devices.len() == 1 {
        devices.first().cloned()
    } else {
        None
    };
    let info = target.ok_or_else(|| {
        anyhow::anyhow!(
            "no device matches ({} device{} visible{})",
            devices.len(),
            if devices.len() == 1 { "" } else { "s" },
            if device_udid.map(|u| !u.is_empty()).unwrap_or(false) {
                format!(" (looked for udid={})", device_udid.unwrap())
            } else {
                String::new()
            }
        )
    })?;
    let conn = ios_core::connect(
        &info.udid,
        ios_core::ConnectOptions {
            pair_record_path: None, // let ios-core use the system default (~/.lockdown or /var/lib/lockdown)
            skip_tunnel: true, // classic lockdownd/AFC only — CoreDevice tunnel not required for AFC
            ..Default::default()
        },
    )
    .await
    .with_context(|| format!("connect {}", info.udid))?;
    Ok(conn)
}

async fn cmd_devices() -> Result<()> {
    let infos = ios_core::list_devices()
        .await
        .with_context(|| "usbmuxd list failed — is the device connected & usbmuxd running?")?;
    if infos.is_empty() {
        println!(
            "No devices visible. Ensure iPhone is connected over USB and the cable is trusted."
        );
        return Ok(());
    }
    println!("Found {} device(s):", infos.len());
    for dev in infos {
        println!(
            "  udid={} connection={} product_vid=0x{:04x}",
            dev.udid, dev.connection_type, dev.product_id
        );
    }
    Ok(())
}

async fn cmd_ls(device: Option<&str>, path: &str) -> Result<()> {
    let conn = get_connected_device(device).await?;
    let entries = afc::scan_media(&conn, path)
        .await
        .with_context(|| format!("scan {path}"))?;
    if entries.is_empty() {
        println!("(empty)");
        return Ok(());
    }
    for entry in entries {
        println!(
            "{} {:>8} | {}",
            if entry.is_dir { "drwx" } else { "-rw-" },
            entry
                .file_size
                .map(|s| s.to_string())
                .unwrap_or_else(|| "-".into()),
            entry.full_path
        );
    }
    Ok(())
}

async fn cmd_pull(device: Option<&str>, remote: &str, local: std::path::PathBuf) -> Result<()> {
    let conn = get_connected_device(device).await?;
    let mut client = afc::open_conn(&conn).await.with_context(|| "open afc")?;
    let data = afc::pull_file(&mut client, remote)
        .await
        .with_context(|| "pull file")?;
    let dest = if local.is_dir() {
        let file_name = remote.rsplit('/').next().unwrap_or("file");
        local.join(file_name)
    } else {
        local
    };
    std::fs::write(&dest, &data).with_context(|| format!("write {:?}", dest))?;
    println!("saved {} bytes → {:?}", data.len(), dest);
    Ok(())
}

async fn cmd_push(device: Option<&str>, local: std::path::PathBuf, remote: &str) -> Result<()> {
    let conn = get_connected_device(device).await?;
    let mut client = afc::open_conn(&conn).await.with_context(|| "open afc")?;
    afc::push_file(&mut client, &local, remote)
        .await
        .with_context(|| "push")?;
    println!("uploaded {:?} → {}", local, remote);
    Ok(())
}

async fn cmd_cdb_info(device: Option<&str>) -> Result<()> {
    let conn = get_connected_device(device).await?;
    let mut client = afc::open_conn(&conn).await.with_context(|| "open afc")?;
    let bytes = afc::pull_file(&mut client, "/iTunes_Control/iTunes/iTunesCDB")
        .await
        .with_context(|| "pull iTunesCDB")?;
    match itunes_cdb::inspect(&bytes) {
        Ok(info) => {
            println!("iTunesCDB inspect ({} bytes)", bytes.len());
            println!("  version: {}", info.header.version);
            println!("  serial_id: {}", info.header.serial_id);
            println!("  hash_indicator: {:x}", info.header.library_cb_indicator);
            println!("  compression: {}", info.header.compression_flag);
            println!("datasets ({} total):", info.datasets.len());
            for (i, d) in info.datasets.iter().enumerate() {
                let label = match d.kind {
                    1 => "tracks",
                    2 => "podcasts",
                    3 => "playlists",
                    4 => "photos",
                    5 => "smart-playlists",
                    other => {
                        println!(
                            "  [{}] kind=0x{:02x} h={}B total={}B",
                            i, other, d.header_length, d.total_length
                        );
                        continue;
                    }
                };
                println!(
                    "  [{}] {}  h={}B total={}B",
                    i, label, d.header_length, d.total_length
                );
            }
        }
        Err(e) => println!("inspect: {}", e),
    }
    Ok(())
}

/// Import media via AFC — push the local audio into the device's Music directory.
/// NOTE: this does not update MediaLibrary.sqlitedb or iTunesCDB. Full "import into music app"
/// requires the ATH/mhsd hash-signing protocol, which is gated by libopod's transactional
/// stage-write engine. Set the `music_updates` feature for that.
async fn cmd_import_media(device: Option<&str>, local_file: std::path::PathBuf) -> Result<()> {
    let conn = get_connected_device(device).await?;
    let path = iphonemagic::musicmod::push_media(&conn, &local_file)
        .await
        .with_context(|| format!("push media {:?}", local_file))?;
    println!("media pushed to {path}");
    println!("Note: device Music app won't see this until the library is updated (TODO Phase 3c).");
    Ok(())
}

/// Insert a synthetic track into a *staged copy* of MediaLibrary.sqlitedb and
/// read it back using the same read-path as `Songs`, to prove the insert pattern.
async fn cmd_sync_test(
    staged_db: std::path::PathBuf,
    title: String,
    album_pid: i64,
    artist_pid: i64,
    album_artist_pid: i64,
    genre_id: i64,
) -> Result<()> {
    let mut track = iphonemagic::sync::TrackToInsert::sensible_defaults();
    track.title  = title.clone();
    track.album_pid = album_pid;
    track.item_artist_pid = artist_pid;
    track.album_artist_pid = album_artist_pid;
    track.genre_id = genre_id;
    track.file_name = format!("{}.mp3", title.to_lowercase().replace(' ', "_"));
    track.path_in_music_dir = format!("F49/{}", track.file_name);
    track.file_size = 42_000_000;
    track.duration = 9_900;
    track.total_time_ms = 180_000.0;
    track.sample_rate = 44100;
    track.bit_rate = 128;
    track.audio_format = 301;

    let item_pid = iphonemagic::sync::stage_insert_track(&staged_db, &track)
        .await
        .with_context(|| "staged insert")?;

    // Now validate: re-open the staged DB, run the same query cmd_songs uses,
    // and confirm the new title surfaces.
    let conn = rusqlite::Connection::open(&staged_db)
        .with_context(|| "reopen staged DB for validation")?;
    let mut st = conn
        .prepare("SELECT ie.item_pid, ie.title, ia.item_artist, al.album, ie.location
                  FROM item_extra ie
                  LEFT JOIN item i       ON i.item_pid = ie.item_pid
                  LEFT JOIN item_artist ia ON ia.item_artist_pid = i.item_artist_pid
                  LEFT JOIN album al      ON al.album_pid = i.album_pid
                  WHERE ie.item_pid = ?")
        .with_context(|| "prepare readback")?;
    let mut rows = st.query(rusqlite::params![item_pid]).with_context(|| "query readback")?;
    let mut found = 0;
    while let Some(r) = rows.next()? {
        found += 1;
        let pid: i64 = r.get(0)?;
        let title: String = r.get(1)?;
        let artist: Option<String> = r.get(2)?;
        let album: Option<String> = r.get(3)?;
        let location: Option<String> = r.get(4)?;
        println!(
            "READBACK ✓ pid={:>7} | title={} | artist={} | album={} | location={}",
            pid,
            title,
            artist.as_deref().unwrap_or("?"),
            album.as_deref().unwrap_or("?"),
            location.as_deref().unwrap_or("?"),
        );
    }
    if found != 1 {
        anyhow::bail!("readback expected 1 row, got {}", found);
    }
    println!("✓ staged insert validated round-trip — no live device touched");
    Ok(())
}

/// Songs command: stage MediaLibrary.sqlitedb and dump all tracks.
async fn cmd_songs(device: Option<&str>) -> Result<()> {
    let conn = get_connected_device(device).await?;
    let staged = iphonemagic::library::stage_library(&conn)
        .await
        .with_context(|| "stage iTunes_Control library files")?;

    let sqlite = staged
        .iter()
        .find(|p| {
            p.file_name()
                .map(|f| f == "iTunes_Control_iTunes_MediaLibrary.sqlitedb")
                .unwrap_or(false)
        })
        .ok_or_else(|| anyhow::anyhow!("MediaLibrary.sqlitedb not staged"))?;

    let db = rusqlite::Connection::open(sqlite).with_context(|| "open MediaLibrary.sqlitedb")?;

    let mut stmt =
        db.prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name LIMIT 60")?;
    let tables: Vec<String> = stmt
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    println!(
        "staged {} ({} bytes)\n{} tables:",
        sqlite.file_name().unwrap().to_string_lossy(),
        std::fs::metadata(sqlite).map(|m| m.len()).unwrap_or(0),
        tables.len()
    );
    for t in &tables {
        println!("  {t}");
    }

    // Real iOS 27 schema: item (pid) + item_extra (title) + item_artist + album joined on pids.
    let sql = "
SELECT ie.item_pid, ie.title, ia.item_artist, al.album, ie.location
FROM item_extra ie
LEFT JOIN item i      ON i.item_pid        = ie.item_pid
LEFT JOIN item_artist ia ON ia.item_artist_pid = i.item_artist_pid
LEFT JOIN album al       ON al.album_pid        = i.album_pid
WHERE ie.title IS NOT NULL
ORDER BY al.album, ie.item_pid
LIMIT 2000
";
    match db.prepare(sql) {
        Ok(mut stmt) => {
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })?;
            let mut n = 0;
            for row in rows {
                if let Ok((pid, title, artist, album, location)) = row {
                    let artist = artist.unwrap_or_else(|| "?".into());
                    let album = album.unwrap_or_default();
                    let location = location.unwrap_or_default();
                    println!(
                        "{:>7} | {:40.40} | {:40.40} | {:40.40} | {}",
                        pid, title, artist, album, location
                    );
                    n += 1;
                }
            }
            println!("({} track{})", n, if n == 1 { "" } else { "s" });
        }
        Err(e) => println!("items query failed: {e}"),
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::from_args();
    match cli.cmd {
        Command::Devices => cmd_devices().await,
        Command::Ls { device, path } => cmd_ls(device.as_deref(), &path).await,
        Command::Pull {
            device,
            remote,
            local,
        } => cmd_pull(device.as_deref(), &remote, local).await,
        Command::Push {
            device,
            local,
            remote,
        } => cmd_push(device.as_deref(), local, &remote).await,
        Command::CdbInfo { device } => cmd_cdb_info(device.as_deref()).await,
        Command::Songs { device } => cmd_songs(device.as_deref()).await,
        Command::ImportMedia { device, local_file } => {
            cmd_import_media(device.as_deref(), local_file).await
        }
        Command::SyncTest { staged_db, title, album_pid, artist_pid, album_artist_pid, genre_id } => {
            cmd_sync_test(staged_db, title, album_pid, artist_pid, album_artist_pid, genre_id).await
        }
        Command::Normalize { staged_db } => {
            let r = iphonemagic::sync::normalize::normalize_album_artists(&staged_db)?;
            println!(
                "normalize: created {} album_artist rows, repointed {} albums, {} unresolved",
                r.album_artists_created, r.albums_repointed, r.albums_unresolved
            );
            if r.albums_unresolved == 0 {
                println!("✓ all album->artist joins resolve");
            }
            Ok(())
        }
        Command::Catalog { device, stage_dir } => {
            let connected = get_connected_device(device.as_deref()).await?;
            let mut afc = iphonemagic::afc::open_conn(&connected).await?;
            iphonemagic::catalog::pull_normalize_emit_json(&mut afc, &stage_dir).await
        }
        Command::Export { device, sync_id, out, stage_dir } => {
            let connected = get_connected_device(device.as_deref()).await?;
            let mut afc = iphonemagic::afc::open_conn(&connected).await?;
            let scratch = stage_dir.join("scratch");
            let local = iphonemagic::catalog::export_track_by_sync_id(
                &mut afc, sync_id, &stage_dir, &out, &scratch,
            ).await?;
            println!("exported to {}", local.display());
            Ok(())
        }
        #[cfg(feature = "gui")]
        Command::Gui => iphonemagic::gui::run_gui().map_err(|e| anyhow::anyhow!("{e}")),
        #[cfg(not(feature = "gui"))]
        Command::Gui => {
            anyhow::bail!("GUI feature is not compiled. Use `cargo build --features gui`.")
        }
    }
}
