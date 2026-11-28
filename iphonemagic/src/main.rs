mod add_plan;
mod artwork;
mod backup;
mod contacts;
mod device;
mod export;
mod hashbag;
mod library;
mod mobilesync;
mod photopush;
mod photos;
mod repair;
mod sortkeys;
mod sync;
mod tags;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// Linux <-> iPhone transfer tool.
///
/// Transport: usbmuxd -> lockdown -> AFC (libimobiledevice-compatible).
/// Library writes: the device-compatible itlp hash-bag scheme.
#[derive(Parser)]
#[command(name = "iphonemagic", version)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Pair/trust the device (lockdown pairing).
    Pair,
    /// Show device info (UDID, iOS version, charging state, FireWireGUID).
    Info {
        /// Device plist XML (e.g. output of `ideviceinfo -x`) to extract the FireWireGUID from
        #[arg(long)]
        plist: Option<PathBuf>,
    },
    /// List files in the media jail (AFC).
    Ls { path: String },
    /// Remove a file in the media jail (AFC).
    Rm { path: String },
    /// Hash a library file into its hash bag (offline, for testing).
    HashBag {
        /// Input file (Locations.itdb / Library.itdb)
        file: PathBuf,
        /// Header: 'M' (library v4) or 'B'
        #[arg(default_value = "M")]
        header: char,
        /// 16-hex-char FireWireGUID
        guid: String,
    },
    /// Pull MediaLibrary.sqlitedb (+wal/shm) from the phone.
    PullDb {
        /// Output directory (default: ./phone-db)
        #[arg(long, default_value = "phone-db")]
        out: PathBuf,
    },
    /// Push a local MediaLibrary.sqlitedb copy back to the phone.
    PushDb {
        /// Local db file to push
        file: PathBuf,
    },
    /// Upload music files (or directories of them) and add them to the
    /// phone's library.
    Add {
        /// mp3/m4a files, or directories to scan recursively
        files: Vec<PathBuf>,
        /// Put all added tracks in this playlist (created or appended)
        #[arg(long)]
        playlist: Option<String>,
        /// Parse "Title - Artist" filenames (yt-dlp channel order) instead of
        /// the default "Artist - Title"
        #[arg(long)]
        artist_right: bool,
    },
    /// List all songs in the phone's library.
    /// List tracks in the phone's library.
    List {
        /// Tab-separated output: pid, artist, title, album, genre, cloud, playlists, artwork path
        #[arg(long)]
        tsv: bool,
    },
    /// Export tracks from the phone's library to local files (iPhone -> PC).
    Export {
        /// Title/artist substring filter (omit to export every track with a file)
        query: Option<String>,
        /// Comma-separated item_pid list (from `list --tsv`) instead of a query
        #[arg(long)]
        pids: Option<String>,
        /// Output directory
        #[arg(long, default_value = "iphone-music")]
        out: PathBuf,
    },
    /// Camera roll: list/pull (iPhone -> PC) or push photos (PC -> iPhone).
    Photos {
        /// Only list what's on the device; don't download
        #[arg(long)]
        list: bool,
        /// List the phone's Photos albums and their database relationships
        #[arg(long)]
        albums: bool,
        /// Create a user album with this title.
        #[arg(long, value_name = "TITLE")]
        album_create: Option<String>,
        /// Delete the user album with this database id.
        #[arg(long, value_name = "ID")]
        album_delete: Option<i64>,
        /// Restore a previously backed-up Photos.sqlite database.
        #[arg(long, value_name = "FILE")]
        restore_database: Option<PathBuf>,
        /// Add the selected --file phone paths to the user album id.
        #[arg(long, value_name = "ID")]
        album_add: Option<i64>,
        /// Remove the selected --file phone paths from the user album id.
        #[arg(long, value_name = "ID")]
        album_remove: Option<i64>,
        /// Push every jpg/png under this directory into the camera roll
        #[arg(long)]
        push: Option<PathBuf>,
        /// Skip any photo whose destination filename already exists
        #[arg(long)]
        skip_existing: bool,
        /// Emit machine-readable per-file progress lines for the GUI
        #[arg(long)]
        progress: bool,
        /// Pull only these phone photo paths, or push only these local files
        #[arg(long = "file")]
        file: Vec<String>,
        /// Output directory
        #[arg(long, default_value = "iphone-photos")]
        out: PathBuf,
    },
    /// Take a screenshot of the phone's current screen.
    Screenshot {
        /// Output file (extension chosen from image data if omitted)
        file: Option<PathBuf>,
    },
    /// Back up the phone's contacts to contacts.vcf + contacts.csv (iPhone -> PC).
    Contacts {
        /// Output directory (also holds the device backup for fast re-runs)
        #[arg(long, default_value = "iphone-contacts")]
        out: PathBuf,
        /// Print a machine-readable contact payload after reading the backup.
        #[arg(long)]
        json: bool,
        /// Export only this format: all, vcf, csv, ldif, outlook, or json.
        #[arg(long, default_value = "all")]
        format: String,
        /// Load contacts from a local JSON working copy instead of the phone.
        #[arg(long)]
        source_json: Option<PathBuf>,
        /// Import a vCard or CSV file into the local JSON working copy.
        #[arg(long)]
        import: Option<PathBuf>,
        /// Import Thunderbird's read-only `abook.sqlite` into the local JSON working copy.
        #[arg(long)]
        thunderbird: Option<PathBuf>,
    },
    /// Probe the live com.apple.mobilesync contacts sync service.
    ContactsProbe {
        /// Computer data-class version to claim (default: try 106, 3, 4, 2, 1).
        #[arg(long)]
        version: Option<u64>,
        /// Pretty-print this many raw record plists for protocol capture.
        #[arg(long, default_value_t = 2)]
        dump: usize,
    },
    /// List the contacts on the phone (live mobilesync read) as JSON.
    ContactsList {
        /// Local directory where per-device MobileSync anchors are persisted.
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// Report which account supplies the phone's Contacts data class.
    ContactsSource,
    /// Push contact changes to the phone (live mobilesync write).
    ContactsApply {
        /// JSON file with {"added":[...],"updated":[...],"deleted":[id,...]} in contacts-list format
        input: PathBuf,
        /// Local directory where per-device MobileSync anchors are persisted.
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
    /// Remove tracks matching a title/artist substring (dry run unless --yes).
    Remove {
        /// Substring to match against title or artist
        query: Option<String>,
        /// Comma-separated item_pid list (from `list --tsv`) instead of a query
        #[arg(long)]
        pids: Option<String>,
        /// Remove every match, not just an unambiguous single one
        #[arg(long)]
        all: bool,
        /// Actually perform the removal
        #[arg(long)]
        yes: bool,
    },
    /// Merge duplicate library rows (same artist+title+album) into one copy each
    /// (dry run unless --yes).
    Dedup {
        /// Actually perform the merge and delete the redundant files
        #[arg(long)]
        yes: bool,
    },
    /// Create (or append to) a playlist; each query adds its matches in order.
    Playlist {
        /// Playlist name
        name: String,
        /// Title/artist substrings; all matches of each are added in order
        queries: Vec<String>,
        /// Comma-separated item pids (from `list --tsv`) instead of queries
        #[arg(long)]
        pids: Option<String>,
        /// Comma-separated item pids to remove from this playlist
        #[arg(long)]
        remove_pids: Option<String>,
        /// Rename this playlist without changing its songs.
        #[arg(long)]
        rename: Option<String>,
        /// Delete this playlist (songs stay on the phone)
        #[arg(long)]
        delete: bool,
    },
    /// List playlists on the phone as TSV (pid, name, track count).
    Playlists,
    /// Match on-device music files to library rows; plan (or apply) DB repair.
    Repair {
        /// Directory holding the music files (e.g. ~/iPhone/iTunes_Control/Music/Iany)
        #[arg(long)]
        music_dir: PathBuf,
        /// MediaLibrary.sqlitedb copy to work on
        #[arg(long)]
        db: PathBuf,
        /// Write a repaired DB copy next to the input (with .repaired suffix)
        #[arg(long)]
        apply: bool,
        /// base_location_id to assign for custom library folders
        #[arg(long, default_value_t = 9001)]
        base_location_id: i64,
    },
    /// Two-way additive sync between the phone and a local music folder.
    Sync {
        /// Local music folder (the folder set in the GUI's Settings)
        dir: PathBuf,
        /// Show what would change without touching the phone
        #[arg(long)]
        dry_run: bool,
    },
    /// List local music files with their tags (path, artist, title, album, genre).
    Local {
        /// Folder to scan recursively
        dir: PathBuf,
        /// Include an embedded-artwork status column and summary.
        #[arg(long)]
        artwork: bool,
    },
    /// Extract embedded artwork from one local media file for a UI preview.
    ArtworkExtract {
        /// Media file containing embedded artwork.
        file: PathBuf,
        /// Directory where the extracted image is written.
        #[arg(long)]
        out: PathBuf,
    },
    /// Download one artwork asset from the phone for a UI preview.
    ArtworkExport {
        /// Artwork relative path from the phone MediaLibrary database.
        #[arg(long)]
        path: String,
        /// Directory where the downloaded image is written.
        #[arg(long)]
        out: PathBuf,
    },
    /// Find and embed missing artwork for a local music folder.
    Artwork {
        /// Folder to scan recursively
        dir: PathBuf,
        /// Download confident matches and embed them into the media files.
        #[arg(long)]
        apply: bool,
    },
}

fn parse_pids(spec: &str) -> anyhow::Result<Vec<i64>> {
    let mut pids = Vec::new();
    for part in spec.split(',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        pids.push(
            p.parse::<i64>()
                .map_err(|e| anyhow::anyhow!("bad pid {p:?}: {e}"))?,
        );
    }
    anyhow::ensure!(!pids.is_empty(), "no valid pids in {spec:?}");
    Ok(pids)
}

/// Pick a file extension from image magic bytes.
fn img_ext(data: &[u8]) -> &'static str {
    match data {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [0xFF, 0xD8, ..] => "jpg",
        [b'B', b'M', ..] => "bmp",
        [b'R', b'I', b'F', b'F', .., b'W', b'E', b'B', b'P'] => "webp",
        [b'I', b'I', 0x2A, ..] | [b'M', b'M', 0x00, ..] => "tif",
        _ => "img",
    }
}

fn safe_artwork_relative_path(relative: &str) -> anyhow::Result<String> {
    let path = std::path::Path::new(relative);
    anyhow::ensure!(!path.is_absolute(), "artwork path must be relative");
    for component in path.components() {
        anyhow::ensure!(
            matches!(component, std::path::Component::Normal(_)),
            "artwork path contains an unsafe component"
        );
    }
    anyhow::ensure!(!relative.trim().is_empty(), "artwork path is empty");
    Ok(relative.replace('\\', "/"))
}

fn write_artwork_file(data: &[u8], out: &PathBuf) -> anyhow::Result<PathBuf> {
    anyhow::ensure!(!data.is_empty(), "artwork image is empty");
    std::fs::create_dir_all(out)?;
    let file = out.join(format!("artwork.{}", img_ext(data)));
    std::fs::write(&file, data)?;
    Ok(file)
}

fn parse_bool_text(value: &str) -> Option<bool> {
    let value = value
        .trim()
        .rsplit_once(": ")
        .map(|(_, value)| value)
        .unwrap_or(value)
        .trim()
        .to_ascii_lowercase();
    match value.as_str() {
        "true" | "yes" | "1" => Some(true),
        "false" | "no" | "0" => Some(false),
        _ => None,
    }
}

fn plist_scalar_text(value: &plist::Value) -> Option<String> {
    value
        .as_string()
        .map(str::to_owned)
        .or_else(|| value.as_boolean().map(|value| value.to_string()))
        .or_else(|| value.as_signed_integer().map(|value| value.to_string()))
        .or_else(|| value.as_unsigned_integer().map(|value| value.to_string()))
}

fn plist_string_list(value: Option<&plist::Value>) -> Vec<String> {
    value
        .and_then(plist::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_string().map(str::to_owned))
        .collect()
}

fn contact_source_report(value: &plist::Value) -> serde_json::Value {
    let contacts = value.as_dictionary().and_then(|dict| dict.get("Contacts"));
    let accounts = plist_string_list(
        contacts
            .and_then(|v| v.as_dictionary())
            .and_then(|dict| dict.get("AccountNames")),
    );
    let sources = plist_string_list(
        contacts
            .and_then(|v| v.as_dictionary())
            .and_then(|dict| dict.get("Sources")),
    );
    let is_icloud = accounts.iter().chain(sources.iter()).any(|entry| {
        entry.eq_ignore_ascii_case("icloud") || entry.to_ascii_lowercase().contains("icloud")
    });
    let source = if is_icloud {
        "iCloud".to_string()
    } else if !sources.is_empty() {
        sources.join(", ")
    } else if !accounts.is_empty() {
        accounts.join(", ")
    } else {
        "Unknown".to_string()
    };
    let usb_sync_available = !is_icloud && source != "Unknown";
    let detail = if is_icloud {
        "iCloud Contacts are enabled; iOS does not expose this account through cable Contacts sync."
    } else if usb_sync_available {
        "The phone reports a cable-visible Contacts source."
    } else {
        "The phone did not report a Contacts account."
    };
    serde_json::json!({
        "source": source,
        "accounts": accounts,
        "sources": sources,
        "usb_sync_available": usb_sync_available,
        "detail": detail,
    })
}

fn external_contact_key(contact: &contacts::Contact) -> Option<String> {
    let uid = contact
        .extra_fields
        .iter()
        .find(|field| field.name.trim().eq_ignore_ascii_case("UID"))
        .map(|field| field.value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty());
    if let Some(uid) = uid {
        return Some(format!("uid:{uid}"));
    }
    let email = contact
        .entries
        .iter()
        .find(|entry| entry.kind == contacts::Kind::Email && !entry.value.trim().is_empty())
        .map(|entry| entry.value.trim().to_ascii_lowercase());
    if let Some(email) = email {
        return Some(format!("email:{email}"));
    }
    let name = format!(
        "{}|{}",
        contact.display_name().trim().to_ascii_lowercase(),
        contact.organization.trim().to_ascii_lowercase()
    );
    (!name.starts_with('|')).then_some(format!("name:{name}"))
}

/// Merge a selected desktop address book into the local workspace without
/// appending a second copy on every refresh. Source UIDs are authoritative;
/// email/name are conservative fallbacks for older cards without a UID.
fn merge_external_contacts(
    mut existing: Vec<contacts::Contact>,
    incoming: Vec<contacts::Contact>,
) -> Vec<contacts::Contact> {
    let mut by_key = std::collections::HashMap::<String, usize>::new();
    let mut deduped = Vec::with_capacity(existing.len() + incoming.len());
    for contact in existing.drain(..) {
        if let Some(key) = external_contact_key(&contact) {
            if by_key.contains_key(&key) {
                continue;
            }
            by_key.insert(key, deduped.len());
        }
        deduped.push(contact);
    }
    let mut next_id = deduped.iter().map(|contact| contact.id).max().unwrap_or(0) + 1;
    for mut contact in incoming {
        if let Some(key) = external_contact_key(&contact) {
            if let Some(index) = by_key.get(&key).copied() {
                contact.id = deduped[index].id;
                deduped[index] = contact;
                continue;
            }
            by_key.insert(key, deduped.len());
        }
        contact.id = next_id;
        next_id += 1;
        deduped.push(contact);
    }
    deduped
}

fn external_contact_source_report(udid: &str) -> Option<serde_json::Value> {
    let output = std::process::Command::new("ideviceinfo")
        .args(["-u", udid, "-q", "com.apple.mobile.data_sync", "-x"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = plist::Value::from_reader(std::io::Cursor::new(output.stdout)).ok()?;
    Some(contact_source_report(&value))
}

/// iOS can return an empty battery domain through the Rust Lockdown adapter.
/// Use the installed compatibility tool as an optional fallback so the GUI
/// can still distinguish a full connected phone from a disconnected one.
#[derive(Default)]
struct ExternalBatteryStatus {
    battery_level: Option<String>,
    charging: Option<bool>,
    external_connected: Option<bool>,
    fully_charged: Option<bool>,
}

impl ExternalBatteryStatus {
    fn value(&self, key: &str) -> Option<&str> {
        match key {
            "BatteryCurrentCapacity" | "BatteryLevel" => self.battery_level.as_deref(),
            "ExternalConnected" => self.external_connected.map(|value| if value { "true" } else { "false" }),
            "FullyCharged" => self.fully_charged.map(|value| if value { "true" } else { "false" }),
            _ => None,
        }
    }
}

fn external_battery_status(udid: &str) -> Option<ExternalBatteryStatus> {
    let output = std::process::Command::new("ideviceinfo")
        .args([
            "-u",
            udid,
            "-q",
            "com.apple.mobile.battery",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let mut battery = ExternalBatteryStatus::default();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let Some((key, value)) = line.split_once(": ") else {
            continue;
        };
        match key {
            "BatteryCurrentCapacity" | "BatteryLevel" => {
                battery.battery_level = Some(value.trim().to_string())
            }
            "BatteryIsCharging" => battery.charging = parse_bool_text(value),
            "ExternalConnected" => battery.external_connected = parse_bool_text(value),
            "FullyCharged" => battery.fully_charged = parse_bool_text(value),
            _ => {}
        }
    }
    (battery.battery_level.is_some()
        || battery.charging.is_some()
        || battery.external_connected.is_some()
        || battery.fully_charged.is_some())
    .then_some(battery)
}

/// Expand files/directories into a sorted list of supported audio files.
pub(crate) fn collect_audio(paths: &[PathBuf]) -> anyhow::Result<Vec<PathBuf>> {
    fn is_audio(p: &std::path::Path) -> bool {
        matches!(
            p.extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .as_deref(),
            Some("mp3") | Some("m4a") | Some("mp4")
        )
    }
    fn walk(p: &std::path::Path, out: &mut Vec<PathBuf>) -> anyhow::Result<()> {
        if p.is_dir() {
            let mut entries: Vec<_> =
                std::fs::read_dir(p)?.collect::<std::result::Result<_, _>>()?;
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                walk(&e.path(), out)?;
            }
        } else if is_audio(p) {
            out.push(p.to_path_buf());
        }
        Ok(())
    }
    let mut out = Vec::new();
    for p in paths {
        walk(p, &mut out)?;
    }
    Ok(out)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Pair => {
            let link = device::find_device().await?;
            println!("device {} is visible via usbmuxd", link.udid);
            Ok(())
        }
        Cmd::Info { plist } => match plist {
            Some(p) => {
                let xml = std::fs::read_to_string(p)?;
                let guid = hashbag::extract_firewire_guid(&xml)?;
                println!("FireWireGUID: {}", hex::encode(guid));
                Ok(())
            }
            None => {
                let link = device::find_device().await?;
                let mut ld = device::lockdown(&link).await?;
                let mut out = std::io::BufWriter::new(std::io::stdout().lock());
                use std::io::Write;
                for key in [
                    "ProductType",
                    "ProductVersion",
                    "DeviceName",
                    "BuildVersion",
                ] {
                    let v = ld
                        .get_value(Some(key), None)
                        .await
                        .ok()
                        .and_then(|x| plist_scalar_text(&x))
                        .unwrap_or_default();
                    if writeln!(out, "{key}: {v}").is_err() {
                        break; // reader went away (e.g. `| head`)
                    }
                }
                let battery = ld
                    .get_value(None, Some("com.apple.mobile.battery"))
                    .await
                    .ok();
                let battery_values = battery.as_ref().and_then(|value| value.as_dictionary());
                let external_battery = external_battery_status(&link.udid);
                for key in [
                    "BatteryCurrentCapacity",
                    "BatteryLevel",
                    "ExternalConnected",
                    "FullyCharged",
                ] {
                    if let Some(value) = battery_values
                        .and_then(|values| values.get(key))
                        .and_then(plist_scalar_text)
                        .or_else(|| {
                            external_battery
                                .as_ref()
                                .and_then(|values| values.value(key))
                                .map(str::to_owned)
                        })
                    {
                        if writeln!(out, "{key}: {value}").is_err() {
                            return Ok(());
                        }
                    }
                }
                let mut charging = battery_values
                    .and_then(|values| values.get("BatteryIsCharging"))
                    .and_then(|value| {
                        value
                            .as_string()
                            .and_then(parse_bool_text)
                            .or_else(|| value.as_boolean())
                            .or_else(|| value.as_signed_integer().map(|v| v != 0))
                            .or_else(|| value.as_unsigned_integer().map(|v| v != 0))
                    });
                if charging.is_none() {
                    charging = external_battery.as_ref().and_then(|battery| battery.charging);
                }
                if let Some(charging) = charging {
                    if writeln!(out, "BatteryIsCharging: {charging}").is_err() {
                        return Ok(());
                    }
                }
                let _ = writeln!(out, "UDID: {}", link.udid);
                Ok(())
            }
        },
        Cmd::Ls { path } => {
            let link = device::find_device().await?;
            let mut afc = device::afc(&link).await?;
            let mut out = std::io::BufWriter::new(std::io::stdout().lock());
            use std::io::Write;
            for name in afc.list_dir(path).await? {
                if writeln!(out, "{name}").is_err() {
                    break; // reader went away (e.g. `| head`)
                }
            }
            Ok(())
        }
        Cmd::Rm { path } => {
            let link = device::find_device().await?;
            let mut afc = device::afc(&link).await?;
            afc.remove(&path).await?;
            println!("removed {path}");
            Ok(())
        }
        Cmd::HashBag { file, header, guid } => {
            let data = std::fs::read(&file)?;
            let hdr = match header {
                'M' => hashbag::HDR_M as usize,
                'B' => hashbag::HDR_B as usize,
                c => anyhow::bail!("header must be M or B, got {c}"),
            };
            let guid_bytes = hex::decode(guid.trim())?;
            anyhow::ensure!(guid_bytes.len() == 8, "GUID must be 16 hex chars");
            let mut g = [0u8; 8];
            g.copy_from_slice(&guid_bytes);
            let bag = hashbag::build_hash_bag(&data, hdr, g);
            std::io::Write::write_all(&mut std::io::stdout().lock(), &bag)?;
            eprintln!(
                "hash bag: {} bytes ({} blocks) for {}",
                bag.len(),
                data.len() / 1024,
                file.display()
            );
            Ok(())
        }
        Cmd::PullDb { out } => {
            let link = device::find_device().await?;
            let mut afc = device::afc(&link).await?;
            let dest = library::pull_db(&mut afc, &out).await?;
            println!("pulled to {}", dest.display());
            Ok(())
        }
        Cmd::PushDb { file } => {
            let link = device::find_device().await?;
            let mut afc = device::afc(&link).await?;
            let mut np = device::notification_proxy(&link).await?;
            device::post_sync_started(&mut np).await;
            library::push_db(&mut afc, &file).await?;
            device::post_sync_finished(&mut np).await;
            println!("pushed {}", file.display());
            Ok(())
        }
        Cmd::Add {
            files,
            playlist,
            artist_right,
        } => {
            anyhow::ensure!(!files.is_empty(), "no files given");
            let audio_files = collect_audio(&files)?;
            anyhow::ensure!(!audio_files.is_empty(), "no audio files found");
            let playlist = playlist.and_then(|name| {
                let trimmed = name.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            });
            println!("reconciling {} selected file(s)", audio_files.len());
            let link = device::find_device().await?;
            let mut afc = device::afc(&link).await?;
            let mut np = device::notification_proxy(&link).await?;
            device::post_sync_started(&mut np).await;
            let work = std::env::temp_dir().join(format!("iphonemagic-{}", std::process::id()));
            let db = library::pull_db(&mut afc, &work).await?;
            let conn = rusqlite::Connection::open(&db)?;
            let mut new_tracks = Vec::new();
            let all_tags = if artist_right {
                audio_files
                    .iter()
                    .map(|f| tags::read_oriented(f, true))
                    .collect::<Vec<_>>()
            } else {
                tags::read_all(&audio_files)
            };
            for (f, tags) in audio_files.iter().zip(all_tags) {
                let meta = std::fs::metadata(f)?;
                let t = library::NewTrack {
                    title: tags.title,
                    artist: tags.artist,
                    album: tags.album,
                    genre: tags.genre,
                    track_number: tags.track_number,
                    disc_number: tags.disc_number,
                    year: tags.year,
                    duration_ms: tags.duration_ms,
                    file_size: meta.len() as i64,
                    location: library::device_filename(
                        f.extension().and_then(|e| e.to_str()).unwrap_or("mp3"),
                    ),
                    artwork: tags.artwork,
                };
                new_tracks.push(t);
            }
            // Plan all work before uploading anything.  Existing identities
            // are linked to the requested playlist instead of copied again.
            let phone_tracks = library::list_tracks(&conn)?;
            let playlist_memberships = if playlist.is_some() {
                library::track_playlist_map(&conn)?
            } else {
                std::collections::HashMap::new()
            };
            let existing = phone_tracks
                .iter()
                .map(|track| add_plan::ExistingTrack {
                    item_pid: track.item_pid,
                    artist: track.artist.clone(),
                    title: track.title.clone(),
                    in_target_playlist: playlist.as_ref().is_some_and(|name| {
                        playlist_memberships
                            .get(&track.item_pid)
                            .is_some_and(|names| names.iter().any(|existing| existing == name))
                    }),
                })
                .collect::<Vec<_>>();
            let candidates = new_tracks
                .iter()
                .map(|track| add_plan::Candidate {
                    artist: track.artist.clone(),
                    title: track.title.clone(),
                })
                .collect::<Vec<_>>();
            let plan = add_plan::build(&candidates, &existing, playlist.is_some());
            let upload_indexes = plan
                .upload_indexes
                .iter()
                .copied()
                .collect::<std::collections::HashSet<_>>();
            let mut uploads = Vec::new();
            let mut to_insert = Vec::new();
            for (index, (f, t)) in audio_files.iter().zip(new_tracks.into_iter()).enumerate() {
                if upload_indexes.contains(&index) {
                    uploads.push((f, t.location.clone()));
                    to_insert.push(t);
                }
            }
            println!("new uploads: {}", to_insert.len());
            if plan.already_on_phone > 0 {
                println!(
                    "already on phone (not uploaded again): {}",
                    plan.already_on_phone
                );
            }
            if plan.duplicate_selection > 0 {
                println!("duplicate selections skipped: {}", plan.duplicate_selection);
            }
            if let Some(name) = &playlist {
                println!(
                    "existing tracks to link to playlist {name:?}: {}",
                    plan.existing_pids_to_link.len()
                );
                println!("already in playlist {name:?}: {}", plan.already_in_playlist);
            }
            // Upload files first, then commit rows. Progress lines are consumed
            // by the GUI; stdout is block-buffered when piped, so flush each one.
            let total = uploads.len();
            for (i, (f, loc)) in uploads.iter().enumerate() {
                library::upload_track(&mut afc, f, loc).await?;
                println!(
                    "PROGRESS\t{}\t{}\t{}",
                    i + 1,
                    total,
                    f.file_name()
                        .map(|s| s.to_string_lossy())
                        .unwrap_or_default()
                );
                let _ = std::io::Write::flush(&mut std::io::stdout());
                println!("uploaded {} -> {}", f.display(), loc);
            }
            for asset in library::artwork_assets(&to_insert) {
                library::upload_artwork(&mut afc, &asset).await?;
            }
            let pids = if to_insert.is_empty() {
                Vec::new()
            } else {
                library::insert_tracks(&conn, &to_insert)?
            };
            let local_tracks = library::mark_local_tracks_available(&conn)?;
            if let Some(name) = &playlist {
                let mut playlist_pids = plan.existing_pids_to_link.clone();
                playlist_pids.extend(pids.iter().copied());
                if !playlist_pids.is_empty() {
                    let added = library::upsert_playlist(&conn, name, &playlist_pids)?;
                    println!("playlist {name:?} linked {added} track(s) in this operation");
                }
            }
            drop(conn);
            library::push_db(&mut afc, &db).await?;
            device::post_sync_finished(&mut np).await;
            println!("marked {} managed track(s) as local", local_tracks);
            if pids.is_empty() && plan.existing_pids_to_link.is_empty() {
                println!("nothing new to add; the selected tracks are already on the phone");
            } else {
                println!("added {} new track(s)", pids.len());
            }
            let _ = std::fs::remove_dir_all(&work);
            Ok(())
        }
        Cmd::List { tsv } => {
            let link = device::find_device().await?;
            let mut afc = device::afc(&link).await?;
            let work = std::env::temp_dir().join(format!("iphonemagic-{}", std::process::id()));
            let db = library::pull_db(&mut afc, &work).await?;
            let conn = rusqlite::Connection::open(&db)?;
            let plists = library::track_playlist_map(&conn)?;
            let mut out = std::io::BufWriter::new(std::io::stdout().lock());
            use std::io::Write;
            for t in library::list_tracks(&conn)? {
                let line = if tsv {
                    let pls = plists
                        .get(&t.item_pid)
                        .map(|v| v.join("\u{1}"))
                        .unwrap_or_default();
                    format!(
                        "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                        t.item_pid,
                        t.artist,
                        t.title,
                        t.album,
                        t.genre,
                        if t.location.is_empty() { 1 } else { 0 },
                        pls,
                        t.artwork_path
                    )
                } else {
                    let loc = if t.location.is_empty() {
                        " (cloud)"
                    } else {
                        ""
                    };
                    format!("{} — {} [{}]{}", t.artist, t.title, t.album, loc)
                };
                if writeln!(out, "{line}").is_err() {
                    break; // broken pipe (e.g. piped into head)
                }
            }
            let _ = std::fs::remove_dir_all(&work);
            Ok(())
        }
        Cmd::Export { query, pids, out } => {
            let link = device::find_device().await?;
            let mut afc = device::afc(&link).await?;
            let work = std::env::temp_dir().join(format!("iphonemagic-{}", std::process::id()));
            let db = library::pull_db(&mut afc, &work).await?;
            let conn = rusqlite::Connection::open(&db)?;
            let tracks = match (&pids, &query) {
                (Some(spec), _) => {
                    let v = parse_pids(spec)?;
                    library::find_by_pids(&conn, &v)?
                }
                (None, Some(q)) => library::find_matches(&conn, q)?,
                (None, None) => library::list_tracks(&conn)?,
            };
            anyhow::ensure!(!tracks.is_empty(), "no tracks matched");
            let n = export::export_tracks(&mut afc, &conn, &tracks, &out).await?;
            println!("exported {n} file(s) to {}", out.display());
            let _ = std::fs::remove_dir_all(&work);
            Ok(())
        }
        Cmd::Photos {
            list,
            albums,
            album_create,
            album_delete,
            restore_database,
            album_add,
            album_remove,
            push,
            skip_existing,
            progress,
            file,
            out,
        } => {
            photos::run(
                list,
                albums,
                album_create,
                album_delete,
                restore_database,
                album_add,
                album_remove,
                push,
                out,
                skip_existing,
                progress,
                file,
            )
            .await
        }
        Cmd::Screenshot { file } => {
            let link = device::find_device().await?;
            let mut ss = match device::screenshotr(&link).await {
                Ok(ss) => ss,
                Err(_) => device::screenshot_rsd(&link).await?, // iOS 17+ lockdown rejects it
            };
            let data = ss.take_screenshot().await?;
            let path =
                file.unwrap_or_else(|| PathBuf::from(format!("screenshot.{}", img_ext(&data))));
            std::fs::write(&path, &data)?;
            println!("saved {} ({} KiB)", path.display(), data.len() / 1024);
            Ok(())
        }
        Cmd::ContactsProbe { version, dump } => {
            let link = device::find_device().await?;
            mobilesync::probe(&link, version, dump).await
        }
        Cmd::ContactsList { state_dir } => {
            let link = device::find_device().await?;
            let contacts = mobilesync::read_contacts(&link, state_dir.as_deref()).await?;
            println!("{}", serde_json::to_string_pretty(&contacts)?);
            Ok(())
        }
        Cmd::ContactsSource => {
            let link = device::find_device().await?;
            let mut lockdown = device::lockdown(&link).await?;
            let data_sync = lockdown
                .get_value(None, Some("com.apple.mobile.data_sync"))
                .await?;
            let mut report = contact_source_report(&data_sync);
            if report["source"] == "Unknown" {
                if let Some(external) = external_contact_source_report(&link.udid) {
                    report = external;
                }
            }
            println!("{}", serde_json::to_string(&report)?);
            Ok(())
        }
        Cmd::ContactsApply { input, state_dir } => {
            let edits: mobilesync::ContactEdits = serde_json::from_slice(&std::fs::read(&input)?)?;
            let link = device::find_device().await?;
            mobilesync::apply_contacts(&link, &edits, state_dir.as_deref()).await
        }
        Cmd::Contacts {
            out,
            json,
            format,
            source_json,
            import,
            thunderbird,
        } => {
            std::fs::create_dir_all(&out)?;
            let list = if let Some(file) = source_json {
                serde_json::from_slice(&std::fs::read(file)?)?
            } else if let Some(file) = import {
                let mut existing = if out.join("contacts.json").is_file() {
                    serde_json::from_slice(&std::fs::read(out.join("contacts.json"))?)?
                } else {
                    Vec::new()
                };
                let mut incoming = match file
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "vcf" | "vcard" => contacts::read_vcf(&file)?,
                    "csv" => contacts::read_csv(&file)?,
                    "json" => serde_json::from_slice(&std::fs::read(&file)?)?,
                    other => anyhow::bail!("unsupported contact import format: {other}"),
                };
                let next_id = existing
                    .iter()
                    .map(|c: &contacts::Contact| c.id)
                    .max()
                    .unwrap_or(0)
                    + 1;
                for (offset, contact) in incoming.iter_mut().enumerate() {
                    contact.id = next_id + offset as i64;
                }
                existing.append(&mut incoming);
                existing
            } else if let Some(file) = thunderbird {
                let existing = if out.join("contacts.json").is_file() {
                    serde_json::from_slice(&std::fs::read(out.join("contacts.json"))?)?
                } else {
                    Vec::new()
                };
                merge_external_contacts(existing, contacts::read_thunderbird(&file)?)
            } else {
                let link = device::find_device().await?;
                let backup_dir = backup::run_backup(&link, &out.join("backup")).await?;
                let ab = backup::backup_file(
                    &backup_dir,
                    "HomeDomain",
                    "Library/AddressBook/AddressBook.sqlitedb",
                )?
                .ok_or_else(|| anyhow::anyhow!("AddressBook.sqlitedb not found in backup"))?;
                println!("AddressBook: {}", ab.display());
                contacts::read_contacts(&ab)?
            };
            contacts::write_json(&list, &out.join("contacts.json"))?;
            let format = format.to_ascii_lowercase();
            if format == "all" || format == "vcf" {
                contacts::write_vcf(&list, &out.join("contacts.vcf"))?;
            }
            if format == "all" || format == "csv" {
                contacts::write_csv(&list, &out.join("contacts.csv"))?;
            }
            if format == "all" || format == "ldif" {
                contacts::write_ldif(&list, &out.join("contacts.ldif"))?;
            }
            if format == "all" || format == "outlook" {
                contacts::write_outlook_csv(&list, &out.join("contacts-outlook.csv"))?;
            }
            if json {
                println!("CONTACTS_JSON");
                println!("{}", serde_json::to_string(&list)?);
            } else {
                println!("{} contact(s) saved in {}", list.len(), out.display());
            }
            Ok(())
        }
        Cmd::Remove {
            query,
            pids,
            all,
            yes,
        } => {
            let link = device::find_device().await?;
            let mut afc = device::afc(&link).await?;
            let mut np = device::notification_proxy(&link).await?;
            device::post_sync_started(&mut np).await;
            let work = std::env::temp_dir().join(format!("iphonemagic-{}", std::process::id()));
            let db = library::pull_db(&mut afc, &work).await?;
            let conn = rusqlite::Connection::open(&db)?;
            let matches = match &pids {
                Some(spec) => {
                    let v = parse_pids(spec)?;
                    library::find_by_pids(&conn, &v)?
                }
                None => {
                    let q = query.as_deref().unwrap_or_default();
                    anyhow::ensure!(!q.is_empty(), "give a query or --pids");
                    library::find_matches(&conn, q)?
                }
            };
            anyhow::ensure!(
                !matches.is_empty(),
                "no track matches {:?}",
                query.unwrap_or_default()
            );
            for t in &matches {
                println!(
                    "match: {} — {} [{}] ({})",
                    t.artist, t.title, t.album, t.item_pid
                );
            }
            if pids.is_none() && matches.len() > 1 && !all {
                anyhow::bail!("{} matches; pass --all to remove them all", matches.len());
            }
            if !yes {
                println!("dry run; pass --yes to remove {} track(s)", matches.len());
                let _ = std::fs::remove_dir_all(&work);
                return Ok(());
            }
            let pids: Vec<i64> = matches.iter().map(|t| t.item_pid).collect();
            println!(
                "REMOVE_PROGRESS\t0\t{}\tUpdating the phone library…",
                matches.len()
            );
            let _ = std::io::Write::flush(&mut std::io::stdout());
            library::delete_tracks(&conn, &pids)?;
            drop(conn);
            library::push_db(&mut afc, &db).await?;
            for (i, track) in matches.iter().enumerate() {
                if track.base_location_id == library::BASE_LOCATION_ID && !track.location.is_empty()
                {
                    match afc
                        .remove(format!("{}/{}", library::MUSIC_DIR, track.location))
                        .await
                    {
                        Ok(()) => println!("deleted file {}", track.location),
                        Err(e) => eprintln!("warn: could not delete {}: {e}", track.location),
                    }
                }
                println!(
                    "REMOVE_PROGRESS\t{}\t{}\t{} — {}",
                    i + 1,
                    matches.len(),
                    track.artist,
                    track.title
                );
                let _ = std::io::Write::flush(&mut std::io::stdout());
            }
            device::post_sync_finished(&mut np).await;
            println!("removed {} track(s)", pids.len());
            let _ = std::fs::remove_dir_all(&work);
            Ok(())
        }
        Cmd::Dedup { yes } => {
            let link = device::find_device().await?;
            let mut afc = device::afc(&link).await?;
            let work = std::env::temp_dir().join(format!("iphonemagic-{}", std::process::id()));
            let db = library::pull_db(&mut afc, &work).await?;
            let conn = rusqlite::Connection::open(&db)?;
            let (removed, files) = library::dedup_tracks(&conn)?;
            drop(conn);
            if !yes {
                if removed.is_empty() {
                    println!("no duplicates found");
                } else {
                    println!(
                        "dry run; pass --yes to merge {} duplicate row(s) and delete {} file(s)",
                        removed.len(),
                        files.len()
                    );
                }
                let _ = std::fs::remove_dir_all(&work);
                return Ok(());
            }
            let mut np = device::notification_proxy(&link).await?;
            device::post_sync_started(&mut np).await;
            library::push_db(&mut afc, &db).await?;
            for f in &files {
                match afc.remove(format!("{}/{}", library::MUSIC_DIR, f)).await {
                    Ok(()) => println!("deleted file {f}"),
                    Err(e) => eprintln!("warn: could not delete {f}: {e}"),
                }
            }
            device::post_sync_finished(&mut np).await;
            println!("merged {} duplicate row(s)", removed.len());
            let _ = std::fs::remove_dir_all(&work);
            Ok(())
        }
        Cmd::Playlist {
            name,
            queries,
            pids: pids_arg,
            remove_pids,
            rename,
            delete,
        } => {
            if let Some(new_name) = rename {
                anyhow::ensure!(queries.is_empty(), "do not provide track queries when renaming a playlist");
                anyhow::ensure!(pids_arg.is_none(), "do not provide track ids when renaming a playlist");
                anyhow::ensure!(remove_pids.is_none(), "do not remove tracks when renaming a playlist");
                anyhow::ensure!(!delete, "do not delete a playlist while renaming it");
                let link = device::find_device().await?;
                let mut afc = device::afc(&link).await?;
                let mut np = device::notification_proxy(&link).await?;
                device::post_sync_started(&mut np).await;
                let work = std::env::temp_dir().join(format!("iphonemagic-{}", std::process::id()));
                let db = library::pull_db(&mut afc, &work).await?;
                let conn = rusqlite::Connection::open(&db)?;
                library::rename_playlist(&conn, &name, &new_name)?;
                drop(conn);
                library::push_db(&mut afc, &db).await?;
                device::post_sync_finished(&mut np).await;
                println!("renamed playlist {name:?} to {new_name:?}");
                let _ = std::fs::remove_dir_all(&work);
                return Ok(());
            }
            if delete {
                let link = device::find_device().await?;
                let mut afc = device::afc(&link).await?;
                let mut np = device::notification_proxy(&link).await?;
                device::post_sync_started(&mut np).await;
                let work = std::env::temp_dir().join(format!("iphonemagic-{}", std::process::id()));
                let db = library::pull_db(&mut afc, &work).await?;
                let conn = rusqlite::Connection::open(&db)?;
                let removed = library::delete_playlist(&conn, &name)?;
                drop(conn);
                library::push_db(&mut afc, &db).await?;
                device::post_sync_finished(&mut np).await;
                println!("deleted playlist {name:?} ({removed} member row(s); songs untouched)");
                let _ = std::fs::remove_dir_all(&work);
                return Ok(());
            }
            if let Some(spec) = &remove_pids {
                let pids = parse_pids(spec)?;
                let link = device::find_device().await?;
                let mut afc = device::afc(&link).await?;
                let mut np = device::notification_proxy(&link).await?;
                device::post_sync_started(&mut np).await;
                let work = std::env::temp_dir().join(format!("iphonemagic-{}", std::process::id()));
                let db = library::pull_db(&mut afc, &work).await?;
                let conn = rusqlite::Connection::open(&db)?;
                let removed = library::remove_from_playlist(&conn, &name, &pids)?;
                drop(conn);
                library::push_db(&mut afc, &db).await?;
                device::post_sync_finished(&mut np).await;
                println!("removed {removed} track(s) from playlist {name:?}");
                let _ = std::fs::remove_dir_all(&work);
                return Ok(());
            }
            let mut pids: Vec<i64> = match &pids_arg {
                Some(spec) => parse_pids(spec)?,
                None => Vec::new(),
            };
            let link = device::find_device().await?;
            let mut afc = device::afc(&link).await?;
            let mut np = device::notification_proxy(&link).await?;
            device::post_sync_started(&mut np).await;
            let work = std::env::temp_dir().join(format!("iphonemagic-{}", std::process::id()));
            let db = library::pull_db(&mut afc, &work).await?;
            let conn = rusqlite::Connection::open(&db)?;
            if pids_arg.is_none() {
                for q in &queries {
                    for t in library::find_matches(&conn, q)? {
                        println!("adding {} — {}", t.artist, t.title);
                        pids.push(t.item_pid);
                    }
                }
            }
            if pids_arg.is_some() || !queries.is_empty() {
                anyhow::ensure!(!pids.is_empty(), "no tracks matched");
            }
            library::upsert_playlist(&conn, &name, &pids)?;
            drop(conn);
            library::push_db(&mut afc, &db).await?;
            device::post_sync_finished(&mut np).await;
            if pids.is_empty() {
                println!("created empty playlist {name:?}");
            } else {
                println!("playlist {name:?} now has {} track(s)", pids.len());
            }
            let _ = std::fs::remove_dir_all(&work);
            Ok(())
        }
        Cmd::Playlists => {
            let link = device::find_device().await?;
            let mut afc = device::afc(&link).await?;
            let work = std::env::temp_dir().join(format!("iphonemagic-{}", std::process::id()));
            let db = library::pull_db(&mut afc, &work).await?;
            let conn = rusqlite::Connection::open(&db)?;
            let mut out = std::io::BufWriter::new(std::io::stdout().lock());
            use std::io::Write;
            for (pid, name, count) in library::list_playlists(&conn)? {
                if writeln!(out, "{pid}\t{name}\t{count}").is_err() {
                    break; // reader went away (e.g. `| head`)
                }
            }
            let _ = std::fs::remove_dir_all(&work);
            Ok(())
        }
        Cmd::Sync { dir, dry_run } => sync::run(&dir, dry_run).await,
        Cmd::Local { dir, artwork } => {
            anyhow::ensure!(dir.is_dir(), "{} is not a directory", dir.display());
            let files = collect_audio(&[dir])?;
            let all_tags = tags::read_all(&files);
            let mut with_artwork = 0usize;
            let mut out = std::io::BufWriter::new(std::io::stdout().lock());
            use std::io::Write;
            for (f, t) in files.iter().zip(all_tags) {
                let has_artwork = t.artwork.as_ref().is_some_and(|a| !a.data.is_empty());
                if has_artwork {
                    with_artwork += 1;
                }
                let write_result = if artwork {
                    writeln!(
                        out,
                        "{}\t{}\t{}\t{}\t{}\t{}",
                        f.display(),
                        t.artist,
                        t.title,
                        t.album,
                        t.genre,
                        if has_artwork { "present" } else { "missing" }
                    )
                } else {
                    writeln!(
                        out,
                        "{}\t{}\t{}\t{}",
                        f.display(),
                        t.artist,
                        t.title,
                        t.album
                    )
                };
                if write_result.is_err() {
                    break;
                }
            }
            if artwork {
                eprintln!(
                    "{} file(s), {} with artwork, {} missing artwork",
                    files.len(),
                    with_artwork,
                    files.len().saturating_sub(with_artwork)
                );
            } else {
                eprintln!("{} file(s)", files.len());
            }
            Ok(())
        }
        Cmd::ArtworkExtract { file, out } => {
            anyhow::ensure!(file.is_file(), "{} is not a file", file.display());
            let tags = tags::read_oriented(&file, false);
            let artwork = tags
                .artwork
                .ok_or_else(|| anyhow::anyhow!("media file has no embedded artwork"))?;
            let output = write_artwork_file(&artwork.data, &out)?;
            println!("{}", output.display());
            Ok(())
        }
        Cmd::ArtworkExport { path, out } => {
            let relative = safe_artwork_relative_path(&path)?;
            let link = device::find_device().await?;
            let mut afc = device::afc(&link).await?;
            let remote = format!("{}/{}", library::ARTWORK_ORIGINALS, relative);
            let mut fd = afc
                .open(
                    &remote,
                    idevice::services::afc::opcode::AfcFopenMode::RdOnly,
                )
                .await
                .map_err(|e| anyhow::anyhow!("open phone artwork {remote}: {e}"))?;
            let data = fd.read_entire().await?;
            fd.close().await?;
            let output = write_artwork_file(&data, &out)?;
            println!("{}", output.display());
            Ok(())
        }
        Cmd::Artwork { dir, apply } => {
            if apply {
                artwork::repair(&dir).await
            } else {
                let (_, summary) = artwork::audit(&dir)?;
                println!(
                    "{} file(s), {} with artwork, {} missing artwork",
                    summary.files, summary.with_artwork, summary.missing_artwork
                );
                Ok(())
            }
        }
        Cmd::Repair {
            music_dir,
            db,
            apply,
            base_location_id,
        } => {
            let files = repair::scan_music_dir(&music_dir)?;
            let rows = repair::load_library(&db)?;
            let (plans, unmatched_files, unmatched_rows) = repair::match_tracks(&files, &rows);
            println!(
                "files: {}  library rows: {}  matched: {}  unmatched files: {}  unmatched rows: {}",
                files.len(),
                rows.len(),
                plans.len(),
                unmatched_files.len(),
                unmatched_rows.len()
            );
            for f in unmatched_files.iter().take(10) {
                println!(
                    "  no row for file: {} — {} / {} [{}]",
                    f.filename, f.artist, f.title, f.album
                );
            }
            for r in unmatched_rows.iter().take(10) {
                println!(
                    "  no file for row: [{}] {} / {} [{}]",
                    r.item_pid, r.artist, r.title, r.album
                );
            }
            if apply {
                let out = db.with_extension("sqlitedb.repaired");
                std::fs::copy(&db, &out)?;
                let conn = rusqlite::Connection::open(&out)?;
                conn.execute_batch("PRAGMA journal_mode=WAL;")?;
                for stmt in repair::plan_sql(&plans, base_location_id, "iTunes_Control/Music/Iany")
                {
                    conn.execute(&stmt, [])?;
                }
                conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")?;
                println!("repaired DB written to {}", out.display());
            } else {
                println!("dry run; pass --apply to write {}.repaired", db.display());
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{merge_external_contacts, parse_bool_text};
    use crate::contacts::{Contact, Field};

    fn source_contact(id: i64, first: &str, uid: &str) -> Contact {
        Contact {
            id,
            first: first.into(),
            last: "Minson".into(),
            middle: String::new(),
            prefix: String::new(),
            suffix: String::new(),
            nickname: String::new(),
            organization: String::new(),
            department: String::new(),
            job_title: String::new(),
            birthday: String::new(),
            phonetic_first: String::new(),
            phonetic_middle: String::new(),
            phonetic_last: String::new(),
            note: String::new(),
            extra_fields: vec![Field {
                name: "UID".into(),
                value: uid.into(),
            }],
            entries: Vec::new(),
        }
    }

    #[test]
    fn parses_boolean_battery_values() {
        assert_eq!(parse_bool_text("true\n"), Some(true));
        assert_eq!(parse_bool_text("BatteryIsCharging: false"), Some(false));
        assert_eq!(parse_bool_text("unknown"), None);
    }

    #[test]
    fn desktop_source_refresh_is_idempotent_and_removes_old_uid_duplicates() {
        let existing = vec![
            source_contact(4, "John", "source-1"),
            source_contact(5, "John", "source-1"),
        ];
        let merged =
            merge_external_contacts(existing, vec![source_contact(0, "Jonathan", "source-1")]);

        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].id, 4);
        assert_eq!(merged[0].first, "Jonathan");
    }
}
