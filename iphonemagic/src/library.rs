//! MediaLibrary.sqlitedb synchronisation over AFC.

use anyhow::Result;
use idevice::services::afc::opcode::AfcFopenMode;
use idevice::services::afc::AfcClient;
use rusqlite::{Connection, OptionalExtension};
use sha1::{Digest, Sha1};
use std::path::{Path, PathBuf};

pub const DB_PATH: &str = "/iTunes_Control/iTunes/MediaLibrary.sqlitedb";
pub const MUSIC_DIR: &str = "/iTunes_Control/Music/Iany";
pub const ARTWORK_ORIGINALS: &str = "/iTunes_Control/iTunes/Artwork/Originals";
pub const BASE_LOCATION_ID: i64 = 9001;
const ARTWORK_SOURCE_TYPE: i64 = 300;
const ARTWORK_VARIANT_TYPE: i64 = 0;
const ITEM_ARTWORK_TYPE: i64 = 1;
const ALBUM_ARTWORK_TYPE: i64 = 6;
const ITEM_ENTITY_TYPE: i64 = 0;
const ALBUM_ENTITY_TYPE: i64 = 4;

fn mac_epoch_now() -> f64 {
    (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as f64)
        - 978307200.0
}

fn new_pid() -> i64 {
    let b = rand_bytes();
    i64::from_be_bytes(b) & 0x3fff_ffff_ffff_ffff
}

fn rand_bytes() -> [u8; 8] {
    // /dev/urandom; sufficient for non-collision pid picking
    use std::io::Read;
    let mut b = [0u8; 8];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .expect("urandom");
    b
}

pub async fn pull_db(afc: &mut AfcClient, out_dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(out_dir)?;
    let dest = out_dir.join("MediaLibrary.sqlitedb");
    for suffix in ["", "-wal", "-shm"] {
        let remote = format!("{DB_PATH}{suffix}");
        let local = out_dir.join(format!("MediaLibrary.sqlitedb{suffix}"));
        match afc.open(&remote, AfcFopenMode::RdOnly).await {
            Ok(mut fd) => {
                let data = fd.read_entire().await?;
                fd.close().await?;
                std::fs::write(&local, &data)?;
            }
            Err(e) if suffix.is_empty() => return Err(anyhow::anyhow!("open {remote}: {e}")),
            Err(_) => {} // optional sidecars
        }
    }
    Ok(dest)
}

/// Atomic push: write a sibling temp file, rename over the live DB, then drop
/// the wal/shm sidecars. A live medialibraryd never sees a truncated DB, so
/// SQLite cannot report corruption and wipe the library. The change is picked
/// up when the daemon next opens the file (reboot, or Music relaunch).
pub async fn push_db(afc: &mut AfcClient, file: &Path) -> Result<()> {
    let data = std::fs::read(file)?;
    let tmp = format!("{DB_PATH}.iphonemagic-tmp");
    let mut fd = afc.open(&tmp, AfcFopenMode::WrOnly).await?;
    fd.write_entire(&data).await?;
    fd.close().await?;
    afc.rename(&tmp, DB_PATH).await?;
    // Remove the sidecars only after the swap: a live daemon keeps its open
    // fds on the old inode and stays consistent; on its next open (reboot)
    // it loads our file cleanly with no stale wal to replay.
    let _ = afc.remove(format!("{DB_PATH}-wal")).await;
    let _ = afc.remove(format!("{DB_PATH}-shm")).await;
    Ok(())
}

fn get_or_create(
    conn: &Connection,
    table: &str,
    id_col: &str,
    name_col: &str,
    sort_col: Option<&str>,
    name: &str,
) -> Result<i64> {
    if name.is_empty() {
        return Ok(0);
    }
    let existing: Option<i64> = conn
        .query_row(
            &format!("SELECT {id_col} FROM {table} WHERE {name_col} = ?1"),
            [name],
            |r| r.get(0),
        )
        .ok();
    if let Some(id) = existing {
        return Ok(id);
    }
    let id = new_pid();
    let grouping = crate::sortkeys::sort_key(name);
    let created = match sort_col {
        Some(sc) => conn.execute(
            &format!("INSERT INTO {table} ({id_col}, {name_col}, {sc}, grouping_key) VALUES (?1, ?2, ?2, ?3)"),
            rusqlite::params![id, name, grouping],
        )?,
        None => conn.execute(
            &format!("INSERT INTO {table} ({id_col}, {name_col}, grouping_key) VALUES (?1, ?2, ?3)"),
            rusqlite::params![id, name, grouping],
        )?,
    };
    anyhow::ensure!(created == 1, "insert into {table} failed");
    Ok(id)
}

pub struct NewTrack {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub track_number: i64,
    pub disc_number: i64,
    pub year: i64,
    pub duration_ms: f64,
    pub file_size: i64,
    pub location: String,
    pub artwork: Option<crate::tags::Artwork>,
}

#[derive(Clone)]
pub struct ArtworkAsset {
    pub relative_path: String,
    pub data: Vec<u8>,
}

/// Use a content-addressed path under Apple's existing Originals layout.
/// The two-character directory is already present on current devices, but
/// upload_artwork also creates it for devices where it is missing.
pub fn artwork_asset(artwork: &crate::tags::Artwork) -> ArtworkAsset {
    let digest = Sha1::digest(&artwork.data);
    let name = hex::encode(digest);
    ArtworkAsset {
        relative_path: format!("{}/{}", &name[..2], name),
        data: artwork.data.clone(),
    }
}

pub fn artwork_assets(tracks: &[NewTrack]) -> Vec<ArtworkAsset> {
    let mut seen = std::collections::HashSet::new();
    tracks
        .iter()
        .filter_map(|track| track.artwork.as_ref().map(artwork_asset))
        .filter(|asset| seen.insert(asset.relative_path.clone()))
        .collect()
}

/// Insert rows for the given tracks; returns the new item_pids.
/// Column set matches the device's actual schema (item has no location_kind_id;
/// item_extra uses date_modified, not date_created).
pub fn insert_tracks(conn: &Connection, tracks: &[NewTrack]) -> Result<Vec<i64>> {
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=OFF;")?;
    conn.execute(
        "INSERT OR IGNORE INTO base_location (base_location_id, path) VALUES (?1, ?2)",
        rusqlite::params![BASE_LOCATION_ID, "iTunes_Control/Music/Iany"],
    )?;
    let mut alloc = crate::sortkeys::SortAllocator::load(conn)?;
    let now = mac_epoch_now();
    let mut pids = Vec::new();
    for t in tracks {
        let item_pid = new_pid();
        let artist_pid = get_or_create(
            conn,
            "item_artist",
            "item_artist_pid",
            "item_artist",
            Some("sort_item_artist"),
            &t.artist,
        )?;
        let album_artist_pid = get_or_create(
            conn,
            "album_artist",
            "album_artist_pid",
            "album_artist",
            Some("sort_album_artist"),
            &t.artist,
        )?;
        let album_pid = get_or_create(
            conn,
            "album",
            "album_pid",
            "album",
            Some("sort_album"),
            &t.album,
        )?;
        let genre_id = get_or_create(conn, "genre", "genre_id", "genre", None, &t.genre)?;
        let title_order = alloc.order_for(conn, &t.title)?;
        let artist_order = alloc.order_for(conn, &t.artist)?;
        conn.execute(
            "INSERT INTO item (item_pid, media_type, title_order, title_order_section,
                item_artist_pid, item_artist_order, item_artist_order_section,
                album_pid, album_artist_pid, genre_id, disc_number, track_number,
                base_location_id, keep_local, keep_local_status,
                keep_local_status_reason, keep_local_constraints,
                in_my_library, date_added)
             VALUES (?1, 8, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12,
                     1, 2, 0, 0, 1, ?13)",
            rusqlite::params![
                item_pid,
                title_order,
                crate::sortkeys::section_of(&t.title),
                artist_pid,
                artist_order,
                crate::sortkeys::section_of(&t.artist),
                album_pid,
                album_artist_pid,
                genre_id,
                t.disc_number,
                t.track_number,
                BASE_LOCATION_ID,
                now as i64
            ],
        )?;
        conn.execute(
            "INSERT INTO item_extra (item_pid, title, sort_title, location, file_size,
                total_time_ms, media_kind, year, date_modified, location_kind_id)
             VALUES (?1, ?2, ?2, ?3, ?4, ?5, 1, ?6, ?7, 1)",
            rusqlite::params![
                item_pid,
                t.title,
                t.location,
                t.file_size,
                t.duration_ms,
                t.year,
                now
            ],
        )?;
        conn.execute(
            "INSERT INTO item_stats (item_pid) VALUES (?1)",
            rusqlite::params![item_pid],
        )?;
        if let Some(artwork) = &t.artwork {
            let asset = artwork_asset(artwork);
            ensure_track_artwork(conn, item_pid, album_pid, &asset)?;
        }
        pids.push(item_pid);
    }
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    Ok(pids)
}

/// Mark tracks written into iPhoneMagic's managed music directory as local.
///
/// iOS can retain the library row and playlist membership while treating a
/// track as unavailable if these flags are left at their default zero values.
/// The original local rows on the device use keep_local=1/status=2, so apply
/// the same state to existing iPhoneMagic rows as well as new inserts.
pub fn mark_local_tracks_available(conn: &Connection) -> Result<usize> {
    Ok(conn.execute(
        "UPDATE item
         SET keep_local = 1,
             keep_local_status = 2,
             keep_local_status_reason = 0,
             keep_local_constraints = 0
         WHERE base_location_id = ?1
           AND in_my_library = 1
           AND media_type = 8
           AND EXISTS(
               SELECT 1 FROM item_extra ie
               WHERE ie.item_pid = item.item_pid AND ie.location <> ''
           )",
        [BASE_LOCATION_ID],
    )?)
}

/// Device-side filename: 32-hex chars + the source extension.
pub fn device_filename(ext: &str) -> String {
    format!(
        "{}{}.{}",
        hex::encode(rand_bytes()),
        hex::encode(rand_bytes()),
        ext
    )
}

#[derive(Clone)]
pub struct TrackRow {
    pub item_pid: i64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub location: String,
    pub base_location_id: i64,
    pub album_pid: i64,
    pub artwork_path: String,
}

const TRACK_COLS: &str = "SELECT i.item_pid, COALESCE(ie.title,''), COALESCE(ia.item_artist,''),
        COALESCE(a.album,''), COALESCE(g.genre,''), COALESCE(ie.location,''), i.base_location_id, i.album_pid
        , COALESCE(
            (SELECT a_item.relative_path
             FROM artwork_token at_item
             JOIN artwork a_item
               ON a_item.artwork_token = at_item.artwork_token
              AND a_item.artwork_source_type = at_item.artwork_source_type
              AND a_item.artwork_variant_type = at_item.artwork_variant_type
             WHERE at_item.entity_pid = i.item_pid AND at_item.entity_type = 0
               AND at_item.artwork_type = 1 AND a_item.relative_path <> ''
             LIMIT 1),
            (SELECT a_album.relative_path
             FROM artwork_token at_album
             JOIN artwork a_album
               ON a_album.artwork_token = at_album.artwork_token
              AND a_album.artwork_source_type = at_album.artwork_source_type
              AND a_album.artwork_variant_type = at_album.artwork_variant_type
             WHERE at_album.entity_pid = i.album_pid AND at_album.entity_type = 4
               AND at_album.artwork_type = 6 AND a_album.relative_path <> ''
             LIMIT 1),
            ''
        )
 FROM item i
 JOIN item_extra ie ON ie.item_pid = i.item_pid
 LEFT JOIN item_artist ia ON ia.item_artist_pid = i.item_artist_pid
 LEFT JOIN album a ON a.album_pid = i.album_pid
 LEFT JOIN genre g ON g.genre_id = i.genre_id
 WHERE i.in_my_library = 1 AND i.media_type = 8";

fn map_rows(
    stmt: &mut rusqlite::Statement<'_>,
    params: &[&dyn rusqlite::ToSql],
) -> Result<Vec<TrackRow>> {
    let rows = stmt
        .query_map(params, |r| {
            Ok(TrackRow {
                item_pid: r.get(0)?,
                title: r.get(1)?,
                artist: r.get(2)?,
                album: r.get(3)?,
                genre: r.get(4)?,
                location: r.get(5)?,
                base_location_id: r.get(6)?,
                album_pid: r.get(7)?,
                artwork_path: r.get(8)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn has_artwork_entity(
    conn: &Connection,
    entity_pid: i64,
    entity_type: i64,
    artwork_type: i64,
) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(
             SELECT 1
             FROM artwork_token at
             JOIN artwork a
               ON a.artwork_token = at.artwork_token
              AND a.artwork_source_type = at.artwork_source_type
              AND a.artwork_variant_type = at.artwork_variant_type
             WHERE at.entity_pid = ?1 AND at.entity_type = ?2
               AND at.artwork_type = ?3 AND at.artwork_variant_type = ?4
               AND a.relative_path <> ''
         )",
        rusqlite::params![entity_pid, entity_type, artwork_type, ARTWORK_VARIANT_TYPE],
        |r| r.get(0),
    )?)
}

fn replace_local_artwork(
    conn: &Connection,
    entity_pid: i64,
    entity_type: i64,
    artwork_type: i64,
    asset: &ArtworkAsset,
) -> Result<()> {
    let old_tokens: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT artwork_token FROM artwork_token
             WHERE entity_pid = ?1 AND entity_type = ?2 AND artwork_type = ?3
               AND artwork_source_type = ?4 AND artwork_variant_type = ?5",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![
                entity_pid,
                entity_type,
                artwork_type,
                ARTWORK_SOURCE_TYPE,
                ARTWORK_VARIANT_TYPE
            ],
            |r| r.get(0),
        )?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };
    conn.execute(
        "DELETE FROM artwork_token
         WHERE entity_pid = ?1 AND entity_type = ?2 AND artwork_type = ?3
           AND artwork_source_type = ?4 AND artwork_variant_type = ?5",
        rusqlite::params![
            entity_pid,
            entity_type,
            artwork_type,
            ARTWORK_SOURCE_TYPE,
            ARTWORK_VARIANT_TYPE
        ],
    )?;
    conn.execute(
        "DELETE FROM best_artwork_token
         WHERE entity_pid = ?1 AND entity_type = ?2 AND artwork_type = ?3
           AND artwork_variant_type = ?4",
        rusqlite::params![entity_pid, entity_type, artwork_type, ARTWORK_VARIANT_TYPE],
    )?;
    for token in old_tokens {
        conn.execute(
            "DELETE FROM artwork
             WHERE artwork_token = ?1 AND artwork_source_type = ?2
               AND artwork_variant_type = ?3
               AND NOT EXISTS(
                   SELECT 1 FROM artwork_token
                   WHERE artwork_token = ?1 AND artwork_source_type = ?2
                     AND artwork_variant_type = ?3
               )",
            rusqlite::params![token, ARTWORK_SOURCE_TYPE, ARTWORK_VARIANT_TYPE],
        )?;
    }

    let token = new_pid().to_string();
    conn.execute(
        "INSERT INTO artwork_token
            (artwork_token, artwork_source_type, artwork_type, entity_pid,
             entity_type, artwork_variant_type)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![
            token,
            ARTWORK_SOURCE_TYPE,
            artwork_type,
            entity_pid,
            entity_type,
            ARTWORK_VARIANT_TYPE
        ],
    )?;
    conn.execute(
        "INSERT INTO artwork
            (artwork_token, artwork_source_type, relative_path, artwork_type,
             interest_data, artwork_variant_type)
         VALUES (?1, ?2, ?3, ?4, NULL, ?5)",
        rusqlite::params![
            token,
            ARTWORK_SOURCE_TYPE,
            asset.relative_path,
            artwork_type,
            ARTWORK_VARIANT_TYPE
        ],
    )?;
    conn.execute(
        "INSERT INTO best_artwork_token
            (entity_pid, entity_type, artwork_type, available_artwork_token,
             fetchable_artwork_token, fetchable_artwork_source_type,
             artwork_variant_type)
         VALUES (?1, ?2, ?3, ?4, '', 0, ?5)",
        rusqlite::params![
            entity_pid,
            entity_type,
            artwork_type,
            token,
            ARTWORK_VARIANT_TYPE
        ],
    )?;
    Ok(())
}

/// Link an embedded image to both the item and its album. Existing non-local
/// artwork is preserved; this only repairs/adds the source type used for
/// files written by iPhoneMagic.
pub fn ensure_track_artwork(
    conn: &Connection,
    item_pid: i64,
    album_pid: i64,
    asset: &ArtworkAsset,
) -> Result<()> {
    replace_local_artwork(conn, item_pid, ITEM_ENTITY_TYPE, ITEM_ARTWORK_TYPE, asset)?;
    if album_pid != 0
        && !has_artwork_entity(conn, album_pid, ALBUM_ENTITY_TYPE, ALBUM_ARTWORK_TYPE)?
    {
        replace_local_artwork(
            conn,
            album_pid,
            ALBUM_ENTITY_TYPE,
            ALBUM_ARTWORK_TYPE,
            asset,
        )?;
    }
    Ok(())
}

pub fn track_has_artwork(conn: &Connection, item_pid: i64) -> Result<bool> {
    has_artwork_entity(conn, item_pid, ITEM_ENTITY_TYPE, ITEM_ARTWORK_TYPE)
}

pub fn list_tracks(conn: &Connection) -> Result<Vec<TrackRow>> {
    let mut stmt = conn.prepare(&format!("{TRACK_COLS} ORDER BY ia.item_artist, ie.title"))?;
    map_rows(&mut stmt, &[])
}

fn escape_like(q: &str) -> String {
    q.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// Case-insensitive substring match on title or artist.
pub fn find_matches(conn: &Connection, query: &str) -> Result<Vec<TrackRow>> {
    let pat = format!("%{}%", escape_like(query));
    let mut stmt = conn.prepare(&format!(
        "{TRACK_COLS} AND (ie.title LIKE ?1 ESCAPE '\\' OR ia.item_artist LIKE ?1 ESCAPE '\\')
         ORDER BY ia.item_artist, ie.title"
    ))?;
    map_rows(&mut stmt, &[&pat as &dyn rusqlite::ToSql])
}

/// Exact lookup by item_pid (the on-device persistent track id).
pub fn find_by_pids(conn: &Connection, pids: &[i64]) -> Result<Vec<TrackRow>> {
    if pids.is_empty() {
        return Ok(Vec::new());
    }
    let list = pids
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let mut stmt = conn.prepare(&format!(
        "{TRACK_COLS} AND i.item_pid IN ({list}) ORDER BY ia.item_artist, ie.title"
    ))?;
    map_rows(&mut stmt, &[])
}

/// Delete the given tracks' rows (playlist membership, stats, extra, item).
pub fn delete_tracks(conn: &Connection, pids: &[i64]) -> Result<()> {
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=OFF;")?;
    for pid in pids {
        conn.execute("DELETE FROM container_item WHERE item_pid = ?1", [pid])?;
        conn.execute("DELETE FROM item_stats WHERE item_pid = ?1", [pid])?;
        conn.execute("DELETE FROM item_extra WHERE item_pid = ?1", [pid])?;
        conn.execute("DELETE FROM item WHERE item_pid = ?1", [pid])?;
    }
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    Ok(())
}

/// Merge duplicate rows with identical artist+title+album: keep one row per
/// group (preferring the copy that has a local file), repoint playlist
/// membership to the kept row (without creating double memberships), and
/// delete the redundant rows. Returns (removed pids, their device filenames).
pub fn dedup_tracks(conn: &Connection) -> Result<(Vec<i64>, Vec<String>)> {
    let rows = {
        let mut stmt = conn.prepare(&TRACK_COLS)?;
        map_rows(&mut stmt, &[])?
    };
    let mut groups: std::collections::HashMap<(String, String, String), Vec<TrackRow>> =
        std::collections::HashMap::new();
    for t in rows {
        groups
            .entry((t.artist.clone(), t.title.clone(), t.album.clone()))
            .or_default()
            .push(t);
    }
    let mut removed = Vec::new();
    let mut files = Vec::new();
    for ((artist, title, _album), group) in groups {
        // Never merge rows with no identity at all (untagged/unknown tracks).
        if group.len() < 2 || (artist.is_empty() && title.is_empty()) {
            continue;
        }
        let mut group = group;
        group.sort_by_key(|t| (t.location.is_empty(), t.item_pid));
        let keep = group[0].item_pid;
        for dup in &group[1..] {
            // Drop the dup's memberships in playlists the kept row is already
            // in, then move its remaining memberships over to the kept row.
            conn.execute(
                "DELETE FROM container_item WHERE item_pid = ?1 AND container_pid IN
                    (SELECT container_pid FROM container_item WHERE item_pid = ?2)",
                rusqlite::params![dup.item_pid, keep],
            )?;
            conn.execute(
                "UPDATE container_item SET item_pid = ?1 WHERE item_pid = ?2",
                rusqlite::params![keep, dup.item_pid],
            )?;
            if !dup.location.is_empty() && dup.base_location_id == BASE_LOCATION_ID {
                files.push(dup.location.clone());
            }
            removed.push(dup.item_pid);
        }
    }
    if !removed.is_empty() {
        delete_tracks(conn, &removed)?;
    }
    Ok((removed, files))
}

/// Create `name` (or append to it) and add the given item_pids in order,
/// skipping tracks already in the playlist. Returns how many were added.
pub fn upsert_playlist(conn: &Connection, name: &str, item_pids: &[i64]) -> Result<usize> {
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=OFF;")?;
    let now = mac_epoch_now() as i64;
    let container_pid: i64 = match conn.query_row(
        "SELECT container_pid FROM container WHERE name = ?1 AND is_hidden = 0",
        [name],
        |r| r.get(0),
    ) {
        Ok(pid) => pid,
        Err(_) => {
            let pid = new_pid();
            let mut alloc = crate::sortkeys::SortAllocator::load(conn)?;
            let order = alloc.order_for(conn, name)?;
            conn.execute(
                "INSERT INTO container (container_pid, distinguished_kind, date_created,
                    date_modified, name, name_order, is_owner, is_editable, parent_pid,
                    contained_media_type, is_hidden, play_order)
                 VALUES (?1, 0, ?2, ?2, ?3, ?4, 1, 0, 0, 8, 0, 1)",
                rusqlite::params![pid, now, name, order],
            )?;
            pid
        }
    };
    let next: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM container_item WHERE container_pid = ?1",
            [container_pid],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let mut added = 0;
    let mut pos = next;
    for pid in item_pids {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM container_item
              WHERE container_pid = ?1 AND item_pid = ?2)",
            rusqlite::params![container_pid, pid],
            |r| r.get(0),
        )?;
        if exists {
            continue; // already a member; keep the song listed once
        }
        conn.execute(
            "INSERT INTO container_item (container_item_pid, container_pid, item_pid, position)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![new_pid(), container_pid, pid, pos],
        )?;
        added += 1;
        pos += 1;
    }
    conn.execute(
        "UPDATE container SET date_modified = ?1 WHERE container_pid = ?2",
        rusqlite::params![now, container_pid],
    )?;
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    Ok(added)
}

/// (container_pid, name, track count) for every user playlist.
pub fn list_playlists(conn: &Connection) -> Result<Vec<(i64, String, i64)>> {
    let mut stmt = conn.prepare(
        "SELECT c.container_pid, c.name,
                (SELECT COUNT(*)
                 FROM container_item ci
                 JOIN item i ON i.item_pid = ci.item_pid
                 WHERE ci.container_pid = c.container_pid
                   AND i.in_my_library = 1
                   AND i.media_type = 8)
         FROM container c
         WHERE c.is_hidden = 0 AND c.distinguished_kind = 0
         ORDER BY c.name",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// item_pid -> playlist names the track belongs to (user playlists only).
pub fn track_playlist_map(
    conn: &Connection,
) -> Result<std::collections::HashMap<i64, Vec<String>>> {
    let mut stmt = conn.prepare(
        "SELECT ci.item_pid, c.name
         FROM container_item ci
         JOIN item i ON i.item_pid = ci.item_pid
         JOIN container c ON c.container_pid = ci.container_pid
         WHERE c.is_hidden = 0 AND c.distinguished_kind = 0
           AND i.in_my_library = 1 AND i.media_type = 8
         ORDER BY c.name",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    let mut map = std::collections::HashMap::new();
    for row in rows {
        let (pid, name) = row?;
        map.entry(pid).or_insert_with(Vec::new).push(name);
    }
    Ok(map)
}

/// Remove the given tracks from one playlist; rows and files stay everywhere else.
pub fn remove_from_playlist(conn: &Connection, name: &str, item_pids: &[i64]) -> Result<usize> {
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=OFF;")?;
    let container_pid: i64 = conn
        .query_row(
            "SELECT container_pid FROM container WHERE name = ?1 AND is_hidden = 0",
            [name],
            |r| r.get(0),
        )
        .map_err(|_| anyhow::anyhow!("playlist {name:?} not found"))?;
    let mut removed = 0;
    for pid in item_pids {
        removed += conn.execute(
            "DELETE FROM container_item WHERE container_pid = ?1 AND item_pid = ?2",
            rusqlite::params![container_pid, pid],
        )?;
    }
    conn.execute(
        "UPDATE container SET date_modified = ?1 WHERE container_pid = ?2",
        rusqlite::params![mac_epoch_now() as i64, container_pid],
    )?;
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    Ok(removed)
}

/// Delete a user playlist and its membership rows; the songs stay on the phone.
pub fn delete_playlist(conn: &Connection, name: &str) -> Result<usize> {
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=OFF;")?;
    let container_pid: i64 = conn
        .query_row(
            "SELECT container_pid FROM container WHERE name = ?1 AND is_hidden = 0",
            [name],
            |r| r.get(0),
        )
        .map_err(|_| anyhow::anyhow!("playlist {name:?} not found"))?;
    let removed = conn.execute(
        "DELETE FROM container_item WHERE container_pid = ?1",
        [container_pid],
    )?;
    conn.execute(
        "DELETE FROM container WHERE container_pid = ?1",
        [container_pid],
    )?;
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    Ok(removed)
}

/// Rename a user playlist without changing its membership rows or songs.
pub fn rename_playlist(conn: &Connection, old_name: &str, new_name: &str) -> Result<()> {
    let old_name = old_name.trim();
    let new_name = new_name.trim();
    anyhow::ensure!(!old_name.is_empty(), "playlist name is empty");
    anyhow::ensure!(!new_name.is_empty(), "new playlist name is empty");
    anyhow::ensure!(old_name != new_name, "playlist name is unchanged");
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=OFF;")?;
    let container_pid: i64 = conn
        .query_row(
            "SELECT container_pid FROM container WHERE name = ?1 AND is_hidden = 0 AND distinguished_kind = 0",
            [old_name],
            |r| r.get(0),
        )
        .map_err(|_| anyhow::anyhow!("playlist {old_name:?} not found"))?;
    let duplicate: Option<i64> = conn
        .query_row(
            "SELECT container_pid FROM container WHERE name = ?1 AND is_hidden = 0 AND distinguished_kind = 0",
            [new_name],
            |r| r.get(0),
        )
        .optional()?;
    anyhow::ensure!(
        duplicate.is_none(),
        "playlist {new_name:?} already exists"
    );
    conn.execute(
        "UPDATE container SET name = ?1, date_modified = ?2 WHERE container_pid = ?3",
        rusqlite::params![new_name, mac_epoch_now() as i64, container_pid],
    )?;
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    Ok(())
}

pub async fn upload_track(afc: &mut AfcClient, local: &Path, device_name: &str) -> Result<()> {
    let data = std::fs::read(local)?;
    let remote = format!("{MUSIC_DIR}/{device_name}");
    let mut fd = afc.open(&remote, AfcFopenMode::WrOnly).await?;
    fd.write_entire(&data).await?;
    fd.close().await?;
    Ok(())
}

pub async fn upload_artwork(afc: &mut AfcClient, asset: &ArtworkAsset) -> Result<()> {
    let remote = format!("{ARTWORK_ORIGINALS}/{}", asset.relative_path);
    if let Ok(existing) = afc.open(&remote, AfcFopenMode::RdOnly).await {
        existing.close().await?;
        return Ok(());
    }

    let prefix = asset
        .relative_path
        .split_once('/')
        .map(|(prefix, _)| prefix)
        .ok_or_else(|| anyhow::anyhow!("invalid artwork path {}", asset.relative_path))?;
    let dir = format!("{ARTWORK_ORIGINALS}/{prefix}");
    if let Err(make_err) = afc.mk_dir(&dir).await {
        afc.list_dir(&dir).await.map_err(|list_err| {
            anyhow::anyhow!("create artwork directory {dir}: {make_err}; verify: {list_err}")
        })?;
    }

    let tmp = format!("{remote}.iphonemagic-tmp");
    let mut fd = afc.open(&tmp, AfcFopenMode::WrOnly).await?;
    fd.write_entire(&asset.data).await?;
    fd.close().await?;
    afc.rename(&tmp, &remote).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filename_shape() {
        let n = device_filename("m4a");
        assert!(n.ends_with(".m4a"));
        assert_eq!(n.len(), 36);
        assert!(n[..32].chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn playlist_views_ignore_orphaned_and_non_music_memberships() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE container (
                container_pid INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                is_hidden INTEGER NOT NULL,
                distinguished_kind INTEGER NOT NULL
            );
            CREATE TABLE item (
                item_pid INTEGER PRIMARY KEY,
                media_type INTEGER NOT NULL,
                in_my_library INTEGER NOT NULL
            );
            CREATE TABLE container_item (
                container_item_pid INTEGER PRIMARY KEY,
                container_pid INTEGER NOT NULL,
                item_pid INTEGER NOT NULL,
                position INTEGER NOT NULL
            );
            INSERT INTO container VALUES (1, 'Test playlist', 0, 0);
            INSERT INTO item VALUES (10, 8, 1);
            INSERT INTO item VALUES (11, 2, 1);
            INSERT INTO item VALUES (12, 8, 0);
            INSERT INTO container_item VALUES (100, 1, 10, 0);
            INSERT INTO container_item VALUES (101, 1, 999, 1);
            INSERT INTO container_item VALUES (102, 1, 11, 2);
            INSERT INTO container_item VALUES (103, 1, 12, 3);",
        )
        .unwrap();

        let playlists = list_playlists(&conn).unwrap();
        assert_eq!(playlists, vec![(1, "Test playlist".to_string(), 1)]);

        let memberships = track_playlist_map(&conn).unwrap();
        assert_eq!(
            memberships.get(&10),
            Some(&vec!["Test playlist".to_string()])
        );
        assert!(!memberships.contains_key(&999));
        assert!(!memberships.contains_key(&11));
        assert!(!memberships.contains_key(&12));
    }

    #[test]
    fn renaming_playlist_preserves_membership_and_rejects_duplicate_names() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE container (
                container_pid INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                is_hidden INTEGER NOT NULL,
                distinguished_kind INTEGER NOT NULL,
                date_modified INTEGER NOT NULL
            );
            CREATE TABLE item (
                item_pid INTEGER PRIMARY KEY,
                media_type INTEGER NOT NULL,
                in_my_library INTEGER NOT NULL
            );
            CREATE TABLE container_item (
                container_item_pid INTEGER PRIMARY KEY,
                container_pid INTEGER NOT NULL,
                item_pid INTEGER NOT NULL,
                position INTEGER NOT NULL
            );
            INSERT INTO container VALUES (1, 'Old name', 0, 0, 0);
            INSERT INTO container VALUES (2, 'Existing name', 0, 0, 0);
            INSERT INTO item VALUES (10, 8, 1);
            INSERT INTO container_item VALUES (100, 1, 10, 0);",
        )
        .unwrap();

        rename_playlist(&conn, "Old name", "Renamed").unwrap();

        let name: String = conn
            .query_row(
                "SELECT name FROM container WHERE container_pid = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(name, "Renamed");
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM container_item WHERE container_pid = 1 AND item_pid = 10",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            1
        );
        assert!(rename_playlist(&conn, "Renamed", "Existing name").is_err());
    }

    #[test]
    fn artwork_rows_are_linked_and_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE artwork_token (
                artwork_token TEXT NOT NULL DEFAULT '',
                artwork_source_type INTEGER NOT NULL DEFAULT 0,
                artwork_type INTEGER NOT NULL DEFAULT 0,
                entity_pid INTEGER NOT NULL DEFAULT 0,
                entity_type INTEGER NOT NULL DEFAULT 0,
                artwork_variant_type INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE best_artwork_token (
                entity_pid INTEGER NOT NULL DEFAULT 0,
                entity_type INTEGER NOT NULL DEFAULT 0,
                artwork_type INTEGER NOT NULL DEFAULT 0,
                available_artwork_token TEXT NOT NULL DEFAULT '',
                fetchable_artwork_token TEXT NOT NULL DEFAULT '',
                fetchable_artwork_source_type INTEGER NOT NULL DEFAULT 0,
                artwork_variant_type INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE artwork (
                artwork_token TEXT NOT NULL DEFAULT '',
                artwork_source_type INTEGER NOT NULL DEFAULT 0,
                relative_path TEXT NOT NULL DEFAULT '',
                artwork_type INTEGER NOT NULL DEFAULT 0,
                interest_data BLOB,
                artwork_variant_type INTEGER NOT NULL DEFAULT 0
            );",
        )
        .unwrap();

        let asset = ArtworkAsset {
            relative_path: "ab/0123456789abcdef".to_string(),
            data: vec![0xff, 0xd8, 0xff, 0xd9],
        };
        ensure_track_artwork(&conn, 11, 22, &asset).unwrap();
        ensure_track_artwork(&conn, 11, 22, &asset).unwrap();

        let item_links: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM artwork_token WHERE entity_pid = 11 AND entity_type = 0",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let album_links: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM artwork_token WHERE entity_pid = 22 AND entity_type = 4",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let best_links: i64 = conn
            .query_row("SELECT COUNT(*) FROM best_artwork_token", [], |r| r.get(0))
            .unwrap();
        assert_eq!((item_links, album_links, best_links), (1, 1, 2));
        assert_eq!(
            conn.query_row(
                "SELECT relative_path FROM artwork WHERE relative_path = 'ab/0123456789abcdef'",
                [],
                |r| r.get::<_, String>(0),
            )
            .unwrap(),
            "ab/0123456789abcdef"
        );
    }

    #[test]
    fn mark_local_tracks_available_repairs_managed_rows_only() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE item (
                item_pid INTEGER PRIMARY KEY,
                base_location_id INTEGER NOT NULL,
                keep_local INTEGER NOT NULL,
                keep_local_status INTEGER NOT NULL,
                keep_local_status_reason INTEGER NOT NULL,
                keep_local_constraints INTEGER NOT NULL,
                in_my_library INTEGER NOT NULL,
                media_type INTEGER NOT NULL
            );
            CREATE TABLE item_extra (item_pid INTEGER PRIMARY KEY, location TEXT NOT NULL);
            INSERT INTO item VALUES (1, 9001, 0, 0, 0, 0, 1, 8);
            INSERT INTO item_extra VALUES (1, 'managed.mp3');
            INSERT INTO item VALUES (2, 9001, 0, 0, 0, 0, 1, 8);
            INSERT INTO item_extra VALUES (2, '');
            INSERT INTO item VALUES (3, 9002, 0, 0, 0, 0, 1, 8);
            INSERT INTO item_extra VALUES (3, 'other.mp3');",
        )
        .unwrap();

        assert_eq!(mark_local_tracks_available(&conn).unwrap(), 1);
        assert_eq!(
            conn.query_row(
                "SELECT keep_local, keep_local_status FROM item WHERE item_pid = 1",
                [],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
            )
            .unwrap(),
            (1, 2)
        );
        assert_eq!(
            conn.query_row(
                "SELECT keep_local, keep_local_status FROM item WHERE item_pid = 2",
                [],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
            )
            .unwrap(),
            (0, 0)
        );
    }
}
