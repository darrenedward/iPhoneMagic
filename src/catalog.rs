//! # Catalog exporter
//!
//! Reads a staged, normalized MediaLibrary.sqlitedb via music-protocol's
//! catalogue reader (the same layer rustunes sync uses for its authoritative
//! read) and emits a comprehensive JSON document: tracks + albums + artists.
//!
//! Everything here is read-only; the output is what our GUI will bind against
//! instead of re-implementing the query logic.

use anyhow::{Context, Result};
use ios_core::{services::afc::AfcClient, ServiceStream};
use serde::Serialize;
use std::path::Path;

#[derive(Serialize, Clone)]
pub struct TrackJson {
    pub sync_id: u64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genre: Option<String>,
    pub composer: Option<String>,
    pub track_number: u32,
    pub track_count: u32,
    pub disc_number: u32,
    pub disc_count: u32,
    pub year: u32,
    pub total_time_ms: u32,
    pub file_size: u64,
    pub is_compilation: bool,
    pub content_rating: u32,
    pub content_rating_level: u32,
    pub available_locally: bool,
    pub afc_path: Option<String>,
    pub playback: PlaybackJson,
}

#[derive(Serialize, Clone)]
pub struct AlbumJson {
    pub sync_id: u64,
    pub name: String,
    pub artist_sync_id: u64,
    pub artist_name: String,
    pub live_track_count: usize,
    pub all_compilations: bool,
    /// Full AFC path of the cached cover art (`/iTunes_Control/...`), when the
    /// device has one for this album.
    pub artwork_path: Option<String>,
}

#[derive(Serialize, Clone)]
pub struct ArtistJson {
    pub sync_id: u64,
    pub name: String,
    pub sort_name: Option<String>,
    pub live_track_count: usize,
}

/// A user playlist (container) distinguished_kind=0 on the phone.
#[derive(Serialize, Clone)]
pub struct PlaylistJson {
    pub name: String,
    /// Member track sync_ids, in playlist order.
    pub sync_ids: Vec<u64>,
}

#[derive(Serialize, Clone)]
pub struct PlaybackJson {
    pub play_count_user: u32,
    pub play_count_recent: u32,
    pub skip_count_user: u32,
    pub skip_count_recent: u32,
    pub has_been_played: bool,
    pub user_rating: u32,
    pub liked_state: u32,
}

#[derive(Serialize, Clone)]
pub struct CatalogJson {
    pub db_user_version: i64,
    pub db_user_version_tested: bool,
    pub db_pid: u64,
    pub primary_container_pid: u64,
    pub music_folders: Vec<String>,
    pub tracks: Vec<TrackJson>,
    pub albums: Vec<AlbumJson>,
    pub artists: Vec<ArtistJson>,
    pub playlists: Vec<PlaylistJson>,
}

const LIVE_DB: &str = "/iTunes_Control/iTunes/MediaLibrary.sqlitedb";
const LIVE_DB_WAL: &str = "/iTunes_Control/iTunes/MediaLibrary.sqlitedb-wal";

/// Stage (pull+normalize) the live library once; returns the path of the
/// staged, normalized sqlite file ready for `read_snapshot`.
pub async fn stage_and_normalize(
    afc: &mut AfcClient<ServiceStream>,
    staged_dir: &Path,
) -> Result<std::path::PathBuf> {
    std::fs::create_dir_all(staged_dir)
        .with_context(|| format!("create staged dir {:?}", staged_dir))?;

    let stage_db = staged_dir.join("MediaLibrary.sqlitedb");
    let stage_wal = staged_dir.join("MediaLibrary.sqlitedb-wal");
    let stage_shm = staged_dir.join("MediaLibrary.sqlitedb-shm");
    // Pull DB+WAL as a consistent pair. If the phone checkpoints
    // (flushing the WAL) between the two pulls, the WAL pull comes
    // back missing — retry the pair; on the last attempt a missing
    // WAL means the just-pulled DB snapshot is complete on its own.
    let mut pulled_wal = false;
    for _attempt in 0..3 {
        let _ = std::fs::remove_file(&stage_db);
        let _ = std::fs::remove_file(&stage_wal);
        let _ = std::fs::remove_file(&stage_shm);
        let have_db = crate::photosync::download_file(afc, LIVE_DB, &stage_db).await?;
        anyhow::ensure!(have_db, "could not read {LIVE_DB} from the phone");
        pulled_wal =
            crate::photosync::download_file(afc, LIVE_DB_WAL, &stage_wal).await?;
        if pulled_wal {
            break;
        }
    }
    if !pulled_wal {
        let _ = std::fs::remove_file(&stage_wal);
    }

    let report = crate::sync::normalize::normalize_album_artists(&stage_db)?;
    eprintln!(
        "normalize: artists_created={} albums_repointed={} sync_minted={} text_cleaned={}",
        report.album_artists_created,
        report.albums_repointed,
        report.sync_ids_minted,
        report.text_fields_cleaned
    );

    // Merge the WAL back and switch the DB to "delete" journal so nothing
    // later mistakes an open WAL for the current state.
    {
        let cc = rusqlite::Connection::open(&stage_db)?;
        cc.pragma_update(None, "wal_checkpoint", "TRUNCATE")?;
        cc.pragma_update(None, "journal_mode", "DELETE")?;
    }
    let wal_sidecar = staged_dir.join("MediaLibrary.sqlitedb-wal");
    if wal_sidecar.exists() {
        std::fs::remove_file(&wal_sidecar)?;
    }
    Ok(stage_db)
}

/// Load the catalog from a staged, normalized DB.
fn load_catalog(
    db_path: &Path,
    scratch_dir: &Path,
) -> Result<music_protocol::catalogue::sqlite::Catalog> {
    std::fs::create_dir_all(scratch_dir)?;
    music_protocol::catalogue::sqlite::read_snapshot(db_path, None, scratch_dir)
        .with_context(|| "music-protocol catalogue read failed")
}

/// Pull one track off the device by its rustunes sync_id. Returns the local
/// file path it landed at.
pub async fn export_track_by_sync_id(
    afc: &mut AfcClient<ServiceStream>,
    sync_id: u64,
    staged_dir: &Path,
    out_dir: &Path,
    scratch_dir: &Path,
) -> Result<std::path::PathBuf> {
    // 1. Stage + normalize.
    let stage_db = stage_and_normalize(afc, staged_dir).await?;

    // 2. Load via the strict reader to find the track.
    let catalog = load_catalog(&stage_db, scratch_dir)?;
    let track = catalog
        .tracks()
        .iter()
        .find(|t| t.sync_id == sync_id)
        .with_context(|| format!("no track with sync_id {} on the device", sync_id))?;

    let afc_path = track
        .afc_path
        .clone()
        .with_context(|| format!("track sync_id={} has no AFC path (not transferred?)", sync_id))?;

    // 3. Pull the bytes.
    std::fs::create_dir_all(out_dir)?;
    let short = track
        .metadata
        .title
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect::<String>();
    let file_ext = afc_path.rsplit('.').next().unwrap_or("m4a").to_owned();
    let local = out_dir.join(format!("{}_{}.{}", short, sync_id, file_ext));
    let data = crate::afc::pull_file(afc, &afc_path).await?;
    std::fs::write(&local, &data)?;
    Ok(local)
}

/// Pull the live DB (+WAL) over an already-open AFC connection, normalize
/// into a rustunes-shape library, then emit the full catalog as JSON on
/// stdout.
pub async fn pull_normalize_emit_json(
    afc: &mut AfcClient<ServiceStream>,
    staged_dir: &Path,
) -> Result<()> {
    let stage_db = stage_and_normalize(afc, staged_dir).await?;
    let scratch = staged_dir.join("scratch");
    std::fs::create_dir_all(&scratch)
        .with_context(|| format!("create scratch {:?}", scratch))?;
    emit_json(&stage_db, None, &scratch)
}

/// Stage + normalize + load the catalog as a JSON-shaped struct (for the GUI
/// to bind against instead of re-implementing the query logic).
pub async fn load_catalog_json(
    afc: &mut AfcClient<ServiceStream>,
    staged_dir: &Path,
) -> Result<CatalogJson> {
    let stage_db = stage_and_normalize(afc, staged_dir).await?;
    let scratch = staged_dir.join("scratch");
    std::fs::create_dir_all(&scratch)
        .with_context(|| format!("create scratch {:?}", scratch))?;
    let catalog = load_catalog(&stage_db, &scratch)?;
    let art = album_artwork_map(&stage_db).unwrap_or_default();
    build_catalog_json(&catalog, &art, &stage_db)
}

/// Resolve each album's cached cover art to an AFC path.
///
/// iOS keeps `album → best_artwork_token → artwork.relative_path`, with the
/// bytes under `/iTunes_Control/iTunes/Artwork/Originals/<relative_path>`.
fn album_artwork_map(db_path: &Path) -> Result<std::collections::HashMap<u64, String>> {
    let conn = rusqlite::Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .with_context(|| format!("open {:?} for artwork lookup", db_path))?;
    let mut stmt = conn.prepare(
        "SELECT a.sync_id, w.relative_path
           FROM album a
           JOIN best_artwork_token b
             ON b.entity_pid = a.album_pid
            AND b.entity_type = 4
            AND b.artwork_type = 6
           JOIN artwork w
             ON w.artwork_token = CAST(b.available_artwork_token AS TEXT)
          WHERE w.artwork_source_type = 300
            AND w.relative_path IS NOT NULL
            AND w.relative_path <> ''",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((r.get::<_, i64>(0)? as u64, r.get::<_, String>(1)?))
    })?;

    let mut out = std::collections::HashMap::new();
    for row in rows {
        let (sync_id, rel) = row?;
        out.insert(
            sync_id,
            format!("/iTunes_Control/iTunes/Artwork/Originals/{rel}"),
        );
    }
    Ok(out)
}

/// User playlists on the phone: visible containers (distinguished
/// kind 0, not hidden), excluding the primary library container,
/// with member track sync_ids in position order.
fn query_phone_playlists(
    conn: &rusqlite::Connection,
    primary_container_pid: u64,
) -> Result<Vec<PlaylistJson>> {
    let mut stmt = conn.prepare(
        "SELECT c.container_pid, c.name, s.sync_id \
         FROM container c \
         JOIN container_item ci ON ci.container_pid = c.container_pid \
         LEFT JOIN item_store s ON s.item_pid = ci.item_pid \
         WHERE c.distinguished_kind = 0 AND c.is_hidden = 0 \
         ORDER BY c.name, c.container_pid, ci.position",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<i64>>(2)?,
        ))
    })?;
    let mut out: Vec<PlaylistJson> = Vec::new();
    let mut index: std::collections::HashMap<i64, usize> = Default::default();
    for row in rows {
        let (pid, name, sync_id) = row?;
        if pid as u64 == primary_container_pid || name.trim().is_empty() {
            continue;
        }
        let idx = *index.entry(pid).or_insert_with(|| {
            out.push(PlaylistJson {
                name: name.clone(),
                sync_ids: Vec::new(),
            });
            out.len() - 1
        });
        if let Some(sid) = sync_id {
            if sid != 0 {
                out[idx].sync_ids.push(sid as u64);
            }
        }
    }
    Ok(out)
}

fn phone_playlists(db_path: &Path, primary_container_pid: u64) -> Vec<PlaylistJson> {
    let Ok(conn) = rusqlite::Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    ) else {
        return Vec::new();
    };
    query_phone_playlists(&conn, primary_container_pid).unwrap_or_default()
}

fn build_catalog_json(
    catalog: &music_protocol::catalogue::sqlite::Catalog,
    art: &std::collections::HashMap<u64, String>,
    db_path: &Path,
) -> Result<CatalogJson> {
    let mut tracks: Vec<TrackJson> = Vec::with_capacity(catalog.tracks().len());
    for track in catalog.tracks() {
        let m = &track.metadata;
        let p = &track.playback;
        tracks.push(TrackJson {
            sync_id: track.sync_id,
            title: m.title.clone(),
            artist: m.artist.clone(),
            album: m.album.clone(),
            album_artist: m.album_artist.clone(),
            genre: m.genre.clone(),
            composer: m.composer.clone(),
            track_number: m.track_number,
            track_count: m.track_count,
            disc_number: m.disc_number,
            disc_count: m.disc_count,
            year: m.year,
            total_time_ms: m.total_time_ms,
            file_size: m.file_size,
            is_compilation: m.is_compilation,
            content_rating: m.content_rating,
            content_rating_level: m.content_rating_level,
            available_locally: track.afc_path.is_some(),
            afc_path: track.afc_path.clone(),
            playback: PlaybackJson {
                play_count_user: p.play_count_user,
                play_count_recent: p.play_count_recent,
                skip_count_user: p.skip_count_user,
                skip_count_recent: p.skip_count_recent,
                has_been_played: p.has_been_played,
                user_rating: p.user_rating,
                liked_state: p.liked_state,
            },
        });
    }

    let mut albums: Vec<AlbumJson> = Vec::with_capacity(catalog.albums().len());
    for album in catalog.albums().values() {
        let artist_name = catalog
            .artists()
            .values()
            .find(|a| a.internal_id == album.artist_internal_id)
            .map(|a| a.name.clone())
            .unwrap_or_else(|| "[unknown]".to_string());
        albums.push(AlbumJson {
            sync_id: album.sync_id,
            name: album.name.clone(),
            artist_sync_id: album.artist_sync_id,
            artist_name,
            live_track_count: album.live_track_count,
            all_compilations: album.all_compilations,
            artwork_path: art.get(&album.sync_id).cloned(),
        });
    }
    let mut artists: Vec<ArtistJson> = Vec::with_capacity(catalog.artists().len());
    for artist in catalog.artists().values() {
        artists.push(ArtistJson {
            sync_id: artist.sync_id,
            name: artist.name.clone(),
            sort_name: artist.sort_name.clone(),
            live_track_count: artist.live_track_count,
        });
    }

    Ok(CatalogJson {
        db_user_version: catalog.user_version(),
        db_user_version_tested: catalog.user_version_tested(),
        db_pid: catalog.database_pid(),
        primary_container_pid: catalog.primary_container_pid(),
        music_folders: catalog.music_folders().iter().cloned().collect(),
        tracks,
        albums,
        artists,
        playlists: phone_playlists(db_path, catalog.primary_container_pid()),
    })
}

/// Render the staging files as JSON to stdout.
pub fn emit_json(
    db_path: &Path,
    wal_path: Option<&Path>,
    scratch_dir: &Path,
) -> Result<()> {
    use music_protocol::catalogue::sqlite;

    let catalog = sqlite::read_snapshot(db_path, wal_path, scratch_dir)
        .with_context(|| "music-protocol catalogue read failed")?;
    let art = album_artwork_map(db_path).unwrap_or_default();
    let out = build_catalog_json(&catalog, &art, db_path)?;
    serde_json::to_writer_pretty(std::io::stdout().lock(), &out)?;
    Ok(())
}

// note: we intentionally don't track PathBuf here; only &Path
#[allow(dead_code)]
fn _unused() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_phone_playlists_groups_filters_and_orders() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE container (container_pid INTEGER, distinguished_kind INTEGER, name TEXT, is_hidden INTEGER);
             CREATE TABLE container_item (container_pid INTEGER, item_pid INTEGER, position INTEGER);
             CREATE TABLE item_store (item_pid INTEGER, sync_id INTEGER);",
        )
        .unwrap();
        // primary/library container (pid 99) — excluded by caller pid
        conn.execute("INSERT INTO container VALUES (99, 0, 'Library', 0)", []).unwrap();
        conn.execute("INSERT INTO container_item VALUES (99, 1, 0)", []).unwrap();
        conn.execute("INSERT INTO item_store VALUES (1, 10)", []).unwrap();
        // user playlist pid 5, members out of position order in inserts
        conn.execute("INSERT INTO container VALUES (5, 0, 'Coldplay', 0)", []).unwrap();
        conn.execute("INSERT INTO container_item VALUES (5, 3, 1)", []).unwrap();
        conn.execute("INSERT INTO container_item VALUES (5, 2, 0)", []).unwrap();
        conn.execute("INSERT INTO item_store VALUES (2, 21)", []).unwrap();
        conn.execute("INSERT INTO item_store VALUES (3, 22)", []).unwrap();
        // hidden container — excluded
        conn.execute("INSERT INTO container VALUES (6, 0, 'Device', 1)", []).unwrap();
        conn.execute("INSERT INTO container_item VALUES (6, 2, 0)", []).unwrap();
        // smart/distinguished container — excluded
        conn.execute("INSERT INTO container VALUES (7, 10000, 'History', 0)", []).unwrap();
        conn.execute("INSERT INTO container_item VALUES (7, 2, 0)", []).unwrap();

        let got = query_phone_playlists(&conn, 99).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].name, "Coldplay");
        assert_eq!(got[0].sync_ids, vec![21, 22]);
    }
}
