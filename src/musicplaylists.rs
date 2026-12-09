//! # Device playlist push (locked MediaLibrary surgery)
//!
//! Creates/updates named playlists on the phone by editing
//! `MediaLibrary.sqlitedb` under the iTunes ATH sync lock — the
//! same locked-swap pattern as [`crate::photosync`]. The
//! container/sort-key logic is ported from iPhoneMagic's
//! `upsert_playlist` + `sortkeys` (their on-device-proven
//! implementation), with row values matched to a playlist
//! created in the phone's Music app (sampled live).
//!
//! Additive only: playlists match by name and their membership
//! is replaced with the local list; phone playlists with no
//! local counterpart are never touched. Tracks not (yet) on
//! the phone are skipped and counted in the summary.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use ios_core::services::afc::AfcClient;
use ios_core::{ConnectedDevice, ServiceStream};
use rusqlite::{Connection, params};

use crate::photosync::SyncLock;

const MUSIC_DB: &str = "iTunes_Control/iTunes/MediaLibrary.sqlitedb";

/// CFAbsoluteTime: seconds since 2001-01-01 (device date columns).
fn mac_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs_f64()
        - 978_307_200.0
}

fn new_pid() -> i64 {
    let mut b = [0u8; 8];
    let read = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .is_ok();
    if read {
        let pid = i64::from_be_bytes(b) & 0x3fff_ffff_ffff_ffff;
        if pid != 0 {
            return pid;
        }
    }
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_nanos();
    ((n >> 8) & 0x3fff_ffff_ffff_ffff) as i64
}

// ---------------------------------------------------------------------------
// Sort keys (ported from iPhoneMagic `sortkeys.rs`).
//
// `name_order` = (1-based rank in sort_key byte order) << 32 with
// midpoint insertion into the low half; `sort_map` persists the
// per-name key/order/section rows on-device.
// ---------------------------------------------------------------------------

const LETTER_BASE: u8 = 0x2B;
const STEP: i64 = 1 << 32;

fn section_of(name: &str) -> i64 {
    for c in name.chars() {
        if c.is_ascii_alphabetic() {
            return (c.to_ascii_uppercase() as u8 - b'A') as i64;
        }
        if c.is_ascii_digit() {
            return 26;
        }
    }
    27
}

fn sort_key(name: &str) -> Vec<u8> {
    let mut key = vec![0x30u8];
    for c in name.chars() {
        if c.is_ascii_alphabetic() {
            key.push(LETTER_BASE + 2 * (c.to_ascii_lowercase() as u8 - b'a'));
        }
    }
    key.push(0x01);
    key.push((name.chars().count() as u8).saturating_add(4).min(0x7F));
    key.push(0x01);
    key.push(0xDC);
    key.push(0x00);
    key
}

struct SortAllocator {
    entries: Vec<(Vec<u8>, i64)>,
}

impl SortAllocator {
    fn load(conn: &Connection) -> Result<Self> {
        let Ok(mut stmt) = conn.prepare("SELECT sort_key, name_order FROM sort_map") else {
            return Ok(Self {
                entries: Vec::new(),
            });
        };
        let entries = stmt.query_map([], |r| {
            let key = match r.get_ref(0)? {
                rusqlite::types::ValueRef::Blob(b) => b.to_vec(),
                rusqlite::types::ValueRef::Text(t) => t.to_vec(),
                _ => Vec::new(),
            };
            Ok((key, r.get(1)?))
        })?;
        let mut entries: Vec<(Vec<u8>, i64)> = entries
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap_or_default();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(Self { entries })
    }

    /// Order value for `name`, inserting a sort_map row if absent.
    /// Empty names keep the device convention: order 0, no row.
    fn order_for(&mut self, conn: &Connection, name: &str) -> Result<i64> {
        if name.is_empty() {
            return Ok(0);
        }
        if let Ok(existing) = conn.query_row(
            "SELECT name_order FROM sort_map WHERE name = ?1",
            [name],
            |r| r.get(0),
        ) {
            return Ok(existing);
        }
        let key = sort_key(name);
        let order = self.midpoint(&key);
        conn.execute(
            "INSERT INTO sort_map (name, name_order, name_section, sort_key)
             VALUES (?1, ?2, ?3, ?4)",
            params![name, order, section_of(name), key],
        )?;
        let pos = self
            .entries
            .binary_search_by(|(k, _)| k.as_slice().cmp(&key))
            .unwrap_or_else(|e| e);
        self.entries.insert(pos, (key, order));
        Ok(order)
    }

    fn midpoint(&self, key: &[u8]) -> i64 {
        let pos = self
            .entries
            .binary_search_by(|(k, _)| k.as_slice().cmp(key))
            .unwrap_or_else(|e| e);
        let lo = pos
            .checked_sub(1)
            .and_then(|j| self.entries.get(j))
            .map(|e| e.1);
        let hi = self.entries.get(pos).map(|e| e.1);
        match (lo, hi) {
            (Some(l), Some(h)) if h - l > 1 => l + (h - l) / 2,
            (Some(l), _) => l + STEP,
            (None, Some(h)) => (h - STEP).max(STEP / 2),
            (None, None) => STEP,
        }
    }
}

// ---------------------------------------------------------------------------
// Database edits (pure logic over an open connection; unit-testable).
// ---------------------------------------------------------------------------

fn upsert_all(conn: &mut Connection, playlists: &[(String, Vec<u64>)]) -> Result<String> {
    let mut alloc = SortAllocator::load(conn)?;
    let now = mac_now();
    let tx = conn.transaction()?;
    let mut summaries = Vec::new();
    let mut skipped = 0usize;

    for (name, sync_ids) in playlists {
        // Resolve catalog sync_ids -> item_pids (dedupe, keep order).
        let mut item_pids: Vec<i64> = Vec::new();
        for sid in sync_ids {
            let pid: std::result::Result<i64, _> = tx.query_row(
                "SELECT item_pid FROM item_store WHERE sync_id = ?1",
                params![*sid as i64],
                |r| r.get(0),
            );
            match pid {
                Ok(p) if !item_pids.contains(&p) => item_pids.push(p),
                _ => skipped += 1,
            }
        }

        let container_pid: i64 = match tx.query_row(
            "SELECT container_pid FROM container
             WHERE name = ?1 AND is_hidden = 0 AND distinguished_kind = 0
               AND contained_media_type = 8
             ORDER BY container_pid LIMIT 1",
            params![name],
            |r| r.get(0),
        ) {
            Ok(pid) => pid,
            Err(_) => {
                let order = alloc.order_for(&tx, name)?;
                let pid = loop {
                    let cand = new_pid();
                    let exists: bool = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM container WHERE container_pid = ?1)",
                        params![cand],
                        |r| r.get(0),
                    )?;
                    if !exists {
                        break cand;
                    }
                };
                tx.execute(
                    "INSERT INTO container (container_pid, distinguished_kind, date_created,
                        date_modified, name, name_order, is_owner, is_editable, parent_pid,
                        contained_media_type, is_hidden, is_saveable, play_order,
                        filepath, orig_date_modified)
                     VALUES (?1, 0, ?2, ?2, ?3, ?4, 1, 0, 0, 8, 0, 1, 0, ?5, ?2)",
                    params![
                        pid,
                        now,
                        name,
                        order,
                        format!(
                            "/var/mobile/Media/iTunes_Control/iTunes/OnTheGoPlaylist_{pid}.plist"
                        )
                    ],
                )?;
                pid
            }
        };

        tx.execute(
            "DELETE FROM container_item WHERE container_pid = ?1",
            params![container_pid],
        )?;
        for (pos, item_pid) in item_pids.iter().enumerate() {
            let ci_pid = loop {
                let cand = new_pid();
                let exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM container_item
                      WHERE container_item_pid = ?1)",
                    params![cand],
                    |r| r.get(0),
                )?;
                if !exists {
                    break cand;
                }
            };
            tx.execute(
                "INSERT INTO container_item (container_item_pid, container_pid, item_pid, position)
                 VALUES (?1, ?2, ?3, ?4)",
                params![ci_pid, container_pid, item_pid, pos as i64],
            )?;
        }
        tx.execute(
            "INSERT OR IGNORE INTO container_seed (container_pid, item_pid, seed_order)
             VALUES (?1, 0, 0)",
            params![container_pid],
        )?;
        tx.execute(
            "INSERT INTO container_item_media_type (container_pid, media_type, count)
             VALUES (?1, 8, ?2)
             ON CONFLICT(container_pid) DO UPDATE SET
                 media_type = excluded.media_type,
                 count = excluded.count",
            params![container_pid, item_pids.len() as i64],
        )?;
        tx.execute(
            "UPDATE container SET date_modified = ?1, filepath = ?2
             WHERE container_pid = ?3",
            params![
                now,
                format!(
                    "/var/mobile/Media/iTunes_Control/iTunes/OnTheGoPlaylist_{container_pid}.plist"
                ),
                container_pid
            ],
        )?;
        summaries.push(format!(
            "{name} ({} track{})",
            item_pids.len(),
            if item_pids.len() == 1 { "" } else { "s" }
        ));
    }
    tx.commit()?;
    Ok(format!(
        "playlists on iPhone: {}; skipped {} unresolved track(s)",
        summaries.join(", "),
        skipped
    ))
}

// ---------------------------------------------------------------------------
// Locked pull -> edit -> checkpoint -> swap (mirrors photosync).
// ---------------------------------------------------------------------------

fn work_dir(state: &Path) -> PathBuf {
    state.join("musicplaylists-work")
}

async fn pull_music_database(
    afc: &mut AfcClient<ServiceStream>,
    work: &Path,
) -> Result<PathBuf> {
    std::fs::create_dir_all(work)?;
    let db = work.join("MediaLibrary.sqlitedb");
    for suffix in ["", "-wal", "-shm"] {
        let local = work.join(format!("MediaLibrary.sqlitedb{suffix}"));
        let remote = format!("{MUSIC_DB}{suffix}");
        if !crate::photosync::download_file(afc, &remote, &local).await? {
            let _ = std::fs::remove_file(&local);
        }
    }
    anyhow::ensure!(db.exists(), "could not read {MUSIC_DB} from the phone");
    let backup = work.join("MediaLibrary.sqlitedb.backup");
    let prev = work.join("MediaLibrary.sqlitedb.backup.prev");
    if backup.exists() {
        let _ = std::fs::rename(&backup, &prev);
    }
    std::fs::copy(&db, &backup)?;
    Ok(db)
}

async fn swap_music_database(afc: &mut AfcClient<ServiceStream>, db: &Path) -> Result<()> {
    let tmp = format!("{MUSIC_DB}.iphonemagic-tmp");
    crate::photosync::upload_stream(afc, db, &tmp).await?;
    afc.rename(&tmp, MUSIC_DB).await?;
    let _ = afc.remove(&format!("{MUSIC_DB}-wal")).await;
    let _ = afc.remove(&format!("{MUSIC_DB}-shm")).await;
    Ok(())
}

/// Create/update the given named playlists on the phone from
/// catalog sync_ids. Returns a one-line summary.
pub async fn push_playlists(
    conn: &ConnectedDevice,
    state: &Path,
    playlists: &[(String, Vec<u64>)],
    progress: &dyn Fn(String),
) -> Result<String> {
    let mut lock = SyncLock::acquire(conn).await?;
    let work = work_dir(state);
    let result = async {
        let db = pull_music_database(lock.afc(), &work).await?;
        let mut db_conn = Connection::open(&db)?;
        db_conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=OFF;")?;
        let summary = upsert_all(&mut db_conn, playlists)?;
        let summary =
            format!("{summary} — force-quit and reopen Music on the phone to update");
        db_conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        drop(db_conn);
        swap_music_database(lock.afc(), &db).await?;
        progress(format!(
            "{summary} (backup kept in {})",
            work.display()
        ));
        Ok::<_, anyhow::Error>(summary)
    }
    .await;
    let finish = lock.finish().await;
    match (result, finish) {
        (Ok(v), Ok(())) => Ok(v),
        (Err(e), Ok(())) => Err(e),
        (Ok(_), Err(f)) => Err(f),
        (Err(e), Err(f)) => Err(anyhow::anyhow!("{e:#}; sync cleanup also failed: {f:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_db() -> (Connection, PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "musicplaylists-test-{}.sqlitedb",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE container (container_pid INTEGER PRIMARY KEY,
                distinguished_kind INTEGER NOT NULL DEFAULT 0,
                date_created REAL NOT NULL DEFAULT 0,
                date_modified REAL NOT NULL DEFAULT 0,
                name TEXT NOT NULL DEFAULT '', name_order INTEGER NOT NULL DEFAULT 0,
                is_owner INTEGER NOT NULL DEFAULT 1, is_editable INTEGER NOT NULL DEFAULT 0,
                parent_pid INTEGER NOT NULL DEFAULT 0,
                contained_media_type INTEGER NOT NULL DEFAULT 0,
                is_hidden INTEGER NOT NULL DEFAULT 0, is_saveable INTEGER NOT NULL DEFAULT 0,
                play_order INTEGER NOT NULL DEFAULT 0, filepath TEXT NOT NULL DEFAULT '',
                orig_date_modified REAL NOT NULL DEFAULT 0);
             CREATE TABLE container_item (container_item_pid INTEGER PRIMARY KEY,
                container_pid INTEGER NOT NULL DEFAULT 0,
                item_pid INTEGER NOT NULL DEFAULT 0,
                position INTEGER NOT NULL DEFAULT 0,
                uuid TEXT NOT NULL DEFAULT '', position_uuid TEXT NOT NULL DEFAULT '',
                occurrence_id TEXT NOT NULL DEFAULT '');
             CREATE TABLE container_item_media_type (container_pid INTEGER PRIMARY KEY,
                media_type INTEGER NOT NULL DEFAULT 0, count INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE container_seed (container_pid INTEGER PRIMARY KEY,
                item_pid INTEGER NOT NULL DEFAULT 0, seed_order INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE sort_map (name TEXT PRIMARY KEY, name_order INTEGER NOT NULL,
                name_section INTEGER NOT NULL, sort_key BLOB);
             CREATE TABLE item_store (item_pid INTEGER PRIMARY KEY, sync_id INTEGER NOT NULL);
             INSERT INTO item_store VALUES (70, -4928023982745737393), (71, 12345);",
        )
        .unwrap();
        (conn, path)
    }

    #[test]
    fn upsert_creates_then_replaces_idempotently() {
        let (mut conn, path) = test_db();
        let sid70 = (-4928023982745737393i64) as u64;
        let pls = vec![("Coldplay".to_string(), vec![sid70, 12345, sid70, 999])];
        let summary = upsert_all(&mut conn, &pls).unwrap();
        assert!(summary.contains("Coldplay (2 tracks)"), "{summary}");
        assert!(summary.contains("skipped 2"), "{summary}");

        let (pid, order): (i64, i64) = conn
            .query_row(
                "SELECT container_pid, name_order FROM container WHERE name = 'Coldplay'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_ne!(order, 0);
        let items: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM container_item WHERE container_pid = ?1",
                params![pid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(items, 2);
        let count: i64 = conn
            .query_row(
                "SELECT count FROM container_item_media_type WHERE container_pid = ?1",
                params![pid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 2);
        let sm: i64 = conn
            .query_row(
                "SELECT name_order FROM sort_map WHERE name = 'Coldplay'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sm, order);

        // Re-run: membership replaced, not appended.
        let summary2 = upsert_all(&mut conn, &pls).unwrap();
        assert!(summary2.contains("Coldplay (2 tracks)"), "{summary2}");
        let items2: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM container_item WHERE container_pid = ?1",
                params![pid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(items2, 2);
        let _ = std::fs::remove_file(&path);
    }
}
