//! Device side of photo sync: the iTunes ATH sync-lock, chunked
//! Photos.sqlite pull/swap over AFC, album mutations and
//! camera-roll push (files into /DCIM/100APPLE + database rows).
//!
//! Every mutation runs inside the sync lock
//! (`com.apple.itunes-mobdev.syncWillStart` → AFC exclusive lock on
//! `/com.apple.itunes.lock_sync` → `syncDidStart` … unlock →
//! `syncDidFinish`), the same lifecycle iTunes/Finder use, so the
//! device's own photo daemon stays out of the database while we
//! work. A pre-change copy of the database is always kept in the
//! work directory (`Photos.sqlite.backup`, previous kept as
//! `Photos.sqlite.backup.prev`).

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use ios_core::services::afc::{AfcClient, AfcError, AfcStatusCode};
use ios_core::services::notificationproxy::NotificationProxyClient;
use ios_core::{ConnectedDevice, ServiceStream};
use rusqlite::Connection;

use crate::photoalbums::{self, AlbumInfo};
use crate::photopush::{self, NewPhoto};

pub const PHOTOS_DB: &str = photopush::PHOTOS_DB;
const DCIM_APPLE: &str = photopush::DCIM_APPLE;
const SYNC_LOCK_PATH: &str = "/com.apple.itunes.lock_sync";
const CHUNK: u64 = 1 << 20;

#[derive(Clone, Debug)]
pub enum AlbumMutation {
    Create(String),
    Delete(i64),
    Add(i64, Vec<String>),
    Remove(i64, Vec<String>),
}

/// Held AFC sync lock + notification-proxy client. Must be finished
/// (unlock + syncDidFinish) exactly once; dropping without finishing
/// leaks the device-side lock until the AFC connection dies.
pub struct SyncLock {
    afc: AfcClient<ServiceStream>,
    fd: u64,
    np: NotificationProxyClient<ServiceStream>,
}

impl SyncLock {
    pub async fn acquire(conn: &ConnectedDevice) -> Result<Self> {
        let stream = conn
            .connect_service("com.apple.mobile.notification_proxy")
            .await
            .context("connect notification_proxy")?;
        let mut np = NotificationProxyClient::new(stream);
        np.post("com.apple.itunes-mobdev.syncWillStart")
            .await
            .context("post syncWillStart")?;

        let mut afc = crate::afc::open_conn(conn).await?;
        let fd = match afc
            .open_file(SYNC_LOCK_PATH, <AfcClient<ServiceStream>>::FILE_MODE_READ_WRITE)
            .await
        {
            Ok(fd) => fd,
            Err(e) => {
                let _ = np.post("com.apple.itunes-mobdev.syncDidFinish").await;
                return Err(e.into());
            }
        };

        if let Err(e) = np.post("com.apple.itunes-mobdev.syncLockRequest").await {
            let _ = afc.close_file(fd).await;
            let _ = np.post("com.apple.itunes-mobdev.syncDidFinish").await;
            return Err(e.into());
        }

        let mut acquired = false;
        for attempt in 0..10 {
            match afc.lock_file(fd, <AfcClient<ServiceStream>>::LOCK_EXCLUSIVE).await {
                Ok(()) => {
                    acquired = true;
                    break;
                }
                Err(AfcError::Status(AfcStatusCode::OpWouldBlock)) if attempt + 1 < 10 => {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                Err(e) => {
                    let _ = afc.close_file(fd).await;
                    let _ = np.post("com.apple.itunes-mobdev.syncDidFinish").await;
                    return Err(e.into());
                }
            }
        }
        if !acquired {
            let _ = afc.close_file(fd).await;
            let _ = np.post("com.apple.itunes-mobdev.syncDidFinish").await;
            anyhow::bail!("timed out waiting for the iTunes sync lock");
        }

        if let Err(e) = np.post("com.apple.itunes-mobdev.syncDidStart").await {
            let _ = afc.lock_file(fd, <AfcClient<ServiceStream>>::LOCK_UNLOCK).await;
            let _ = afc.close_file(fd).await;
            let _ = np.post("com.apple.itunes-mobdev.syncDidFinish").await;
            return Err(e.into());
        }

        Ok(Self { afc, fd, np })
    }

    /// Shared AFC client for other locked-swap writers
    /// (music playlists) so the lock lifecycle stays in one place.
    pub(crate) fn afc(&mut self) -> &mut AfcClient<ServiceStream> {
        &mut self.afc
    }

    pub async fn finish(mut self) -> Result<()> {
        let unlock = self.afc.lock_file(self.fd, <AfcClient<ServiceStream>>::LOCK_UNLOCK).await;
        let close = self.afc.close_file(self.fd).await;
        let post = self
            .np
            .post("com.apple.itunes-mobdev.syncDidFinish")
            .await;
        unlock?;
        close?;
        post?;
        Ok(())
    }
}

/// Stream-download one AFC file in chunks (whole-file helpers in
/// ios-core cap at 256 MB; Photos.sqlite can exceed that).
/// Returns false when the remote file does not exist.
pub(crate) async fn download_file(
    afc: &mut AfcClient<ServiceStream>,
    remote: &str,
    local: &Path,
) -> Result<bool> {
    let fd = match tokio::time::timeout(
        Duration::from_secs(30),
        afc.open_file(remote, <AfcClient<ServiceStream>>::FILE_MODE_READ_ONLY),
    )
    .await
    {
        Ok(Ok(fd)) => fd,
        _ => return Ok(false),
    };
    let result = async {
        let mut out = std::fs::File::create(local)?;
        let mut offset = 0u64;
        loop {
            // A sleeping phone can stall a read indefinitely; time
            // out per chunk so the serial worker queue never wedges.
            let bytes = match tokio::time::timeout(
                Duration::from_secs(30),
                afc.pread(fd, CHUNK, offset),
            )
            .await
            {
                Ok(r) => r?,
                Err(_) => anyhow::bail!(
                    "timed out reading {remote} at offset {offset} (phone asleep?)"
                ),
            };
            if bytes.is_empty() {
                break;
            }
            out.write_all(&bytes)?;
            offset += bytes.len() as u64;
        }
        Ok::<(), anyhow::Error>(())
    }
    .await;
    let _ = afc.close_file(fd).await;
    result?;
    Ok(true)
}

/// Stream-upload one local file in chunks.
pub(crate) async fn upload_stream(
    afc: &mut AfcClient<ServiceStream>,
    local: &Path,
    remote: &str,
) -> Result<()> {
    let mut data = std::fs::read(local)?;
    let fd = match tokio::time::timeout(
        Duration::from_secs(30),
        afc.open_file(remote, <AfcClient<ServiceStream>>::FILE_MODE_WRITE_ONLY_CREATE_TRUNC),
    )
    .await
    {
        Ok(r) => r?,
        Err(_) => anyhow::bail!("timed out opening {remote} for write"),
    };
    let mut offset = 0u64;
    while !data.is_empty() {
        let n = data.len().min(1 << 20);
        let chunk = data.split_off(n);
        match tokio::time::timeout(Duration::from_secs(30), afc.pwrite(fd, &data, offset))
            .await
        {
            Ok(r) => r?,
            Err(_) => anyhow::bail!("timed out writing {remote} at offset {offset}"),
        };
        offset += data.len() as u64;
        data = chunk;
    }
    afc.close_file(fd).await?;
    Ok(())
}

fn work_dir(state: &Path) -> PathBuf {
    state.join("photos-work")
}

/// Pull Photos.sqlite (+wal/-shm) into `work`, rotating the previous
/// pre-change backup. Returns the local database path.
async fn pull_photo_database(
    afc: &mut AfcClient<ServiceStream>,
    work: &Path,
) -> Result<PathBuf> {
    std::fs::create_dir_all(work)?;
    let db = work.join("Photos.sqlite");
    for suffix in ["", "-wal", "-shm"] {
        let local = work.join(format!("Photos.sqlite{suffix}"));
        let remote = format!("{PHOTOS_DB}{suffix}");
        if !download_file(afc, &remote, &local).await? {
            let _ = std::fs::remove_file(&local);
        }
    }
    anyhow::ensure!(db.exists(), "could not read {PHOTOS_DB} from the phone");
    let backup = work.join("Photos.sqlite.backup");
    let prev = work.join("Photos.sqlite.backup.prev");
    if backup.exists() {
        let _ = std::fs::rename(&backup, &prev);
    }
    std::fs::copy(&db, &backup)?;
    Ok(db)
}

/// Atomically replace the on-device database: upload to a temp name,
/// rename over Photos.sqlite, drop the stale WAL/SHM.
async fn swap_photo_database(afc: &mut AfcClient<ServiceStream>, db: &Path) -> Result<()> {
    let tmp = format!("{PHOTOS_DB}.iphonemagic-tmp");
    upload_stream(afc, db, &tmp).await?;
    afc.rename(&tmp, PHOTOS_DB).await?;
    let _ = afc.remove(&format!("{PHOTOS_DB}-wal")).await;
    let _ = afc.remove(&format!("{PHOTOS_DB}-shm")).await;
    Ok(())
}

/// Read-only album listing: pull a copy of the database (no sync
/// lock needed for a read) and parse it.
pub async fn list_albums(conn: &ConnectedDevice, state: &Path) -> Result<Vec<AlbumInfo>> {
    let mut afc = crate::afc::open_conn(conn).await?;
    let work = work_dir(state).join("list");
    std::fs::create_dir_all(&work)?;
    let db = work.join("Photos.sqlite");
    for suffix in ["", "-wal", "-shm"] {
        let local = work.join(format!("Photos.sqlite{suffix}"));
        let remote = format!("{PHOTOS_DB}{suffix}");
        if !download_file(&mut afc, &remote, &local).await? {
            let _ = std::fs::remove_file(&local);
        }
    }
    anyhow::ensure!(db.exists(), "could not read {PHOTOS_DB} from the phone");
    let conn_db = Connection::open(&db)?;
    let list = photoalbums::list_albums(&conn_db)?;
    save_albums_cache(state, &list);
    Ok(list)
}

/// On-disk album-list cache: listing albums otherwise re-pulls the
/// whole Photos database (hundreds of MB) on every Photos visit.
/// Invalidated by mutations/deletes; Rescan forces a fresh pull.
fn albums_cache_path(state: &Path) -> PathBuf {
    work_dir(state).join("albums-cache.json")
}

pub(crate) fn load_cached_albums(state: &Path) -> Option<Vec<AlbumInfo>> {
    let raw = std::fs::read_to_string(albums_cache_path(state)).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_albums_cache(state: &Path, list: &[AlbumInfo]) {
    let _ = std::fs::create_dir_all(work_dir(state));
    if let Ok(raw) = serde_json::to_string(list) {
        let _ = std::fs::write(albums_cache_path(state), raw);
    }
}

/// Run one album mutation inside the sync lock; returns the result
/// message plus the refreshed album list (read from the edited
/// database before the swap).
pub async fn mutate_album(
    conn: &ConnectedDevice,
    state: &Path,
    mutation: AlbumMutation,
    progress: &dyn Fn(String),
) -> Result<(String, Vec<AlbumInfo>)> {
    let mut lock = SyncLock::acquire(conn).await?;
    let work = work_dir(state);
    let result = async {
        let db = pull_photo_database(&mut lock.afc, &work).await?;
        let db_conn = Connection::open(&db)?;
        db_conn.execute_batch("PRAGMA foreign_keys=OFF; PRAGMA journal_mode=WAL;")?;
        let message = match &mutation {
            AlbumMutation::Create(title) => photoalbums::create_album(&db_conn, title)?,
            AlbumMutation::Delete(id) => photoalbums::delete_album(&db_conn, *id)?,
            AlbumMutation::Add(id, files) => {
                photoalbums::change_album_membership(&db_conn, *id, files, true)?
            }
            AlbumMutation::Remove(id, files) => {
                photoalbums::change_album_membership(&db_conn, *id, files, false)?
            }
        };
        let albums = photoalbums::list_albums(&db_conn)?;
        save_albums_cache(state, &albums);
        db_conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        drop(db_conn);
        swap_photo_database(&mut lock.afc, &db).await?;
        progress(format!(
            "{message} — force-quit and reopen Photos on the phone to update (backup kept in {})",
            work.display()
        ));
        Ok::<_, anyhow::Error>((message, albums))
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

/// Push local JPEG/PNG files into the phone photo library: files
/// land in /DCIM/100APPLE with continuing IMG_NNNN numbering, then
/// database rows are inserted inside one sync-locked transaction
/// (fresh pull, insert, checkpoint, atomic swap). Uploads happen
/// before the pull so the pull→swap window — during which the
/// daemon's own WAL writes would be discarded by the swap — stays
/// as short as possible.
/// Repair NULL insert-time state columns on previously pushed
/// assets (locked pull → COALESCE updates → checkpoint → swap).
pub async fn repair_asset_states(conn: &ConnectedDevice, state: &Path) -> Result<usize> {
    let mut lock = SyncLock::acquire(conn).await?;
    let work = work_dir(state);
    let result = async {
        let db = pull_photo_database(&mut lock.afc, &work).await?;
        let db_conn = Connection::open(&db)?;
        let touched = photopush::repair_states(&db_conn)?;
        db_conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        drop(db_conn);
        swap_photo_database(&mut lock.afc, &db).await?;
        Ok::<_, anyhow::Error>(touched)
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

/// Where pushed photos land album-wise.
#[derive(Clone, Debug)]
pub enum AlbumTarget {
    Existing(i64),
    New(String),
}

/// Shared locked core: upload parsed files with continuing IMG
/// numbering, fresh-pull the database, insert rows, run `with_conn`
/// against the open database, checkpoint, atomic-swap. Returns the
/// remote paths of the pushed files.
async fn push_locked(
    afc: &mut AfcClient<ServiceStream>,
    work: &Path,
    parsed: &[(PathBuf, photopush::PhotoMeta, i64)],
    progress: &dyn Fn(String),
    with_conn: impl FnOnce(&Connection, &[NewPhoto]) -> Result<()>,
) -> Result<Vec<String>> {
    let names = afc.list_dir(DCIM_APPLE).await?;
    let next = names
        .iter()
        .filter_map(|n| {
            n.strip_prefix("IMG_")
                .and_then(|r| r.split('.').next())
                .and_then(|d| d.parse::<u32>().ok())
        })
        .max()
        .unwrap_or(0)
        + 1;

    let mut photos: Vec<NewPhoto> = Vec::new();
    for (i, (path, meta, size)) in parsed.iter().enumerate() {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        let (ext, uti) = match ext.as_str() {
            "png" => ("PNG", "public.png"),
            "heic" => ("HEIC", "public.heic"),
            "heif" => ("HEIF", "public.heic"),
            "mov" => ("MOV", "com.apple.quicktime-movie"),
            "mp4" | "m4v" => ("MP4", "public.mpeg-4"),
            _ => ("JPG", "public.jpeg"),
        };
        photos.push(NewPhoto {
            filename: format!("IMG_{:04}.{}", next + i as u32, ext),
            duration: meta.duration,
            uuid: photopush::new_uuid(),
            uti,
            meta: meta.clone(),
            file_size: *size,
        });
    }

    // Upload files first: stray files without rows are invisible,
    // rows without files would show as broken thumbnails.
    for (i, (path, _, _)) in parsed.iter().enumerate() {
        let remote = format!("{DCIM_APPLE}/{}", photos[i].filename);
        progress(format!("pushing {} → {remote}", path.display()));
        upload_stream(afc, path, &remote).await?;
    }

    let db = pull_photo_database(afc, work).await?;
    let db_conn = Connection::open(&db)?;
    photopush::insert_photos(&db_conn, &photos)?;
    with_conn(&db_conn, &photos)?;
    db_conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    drop(db_conn);
    swap_photo_database(afc, &db).await?;
    Ok(photos
        .iter()
        .map(|p| format!("{DCIM_APPLE}/{}", p.filename))
        .collect())
}

fn finish_result<T>(result: Result<T>, finish: Result<()>) -> Result<T> {
    match (result, finish) {
        (Ok(v), Ok(())) => Ok(v),
        (Err(e), Ok(())) => Err(e),
        (Ok(_), Err(f)) => Err(f),
        (Err(e), Err(f)) => Err(anyhow::anyhow!("{e:#}; sync cleanup also failed: {f:#}")),
    }
}

fn parse_local_files(
    files: &[PathBuf],
    progress: &dyn Fn(String),
) -> Result<Vec<(PathBuf, photopush::PhotoMeta, i64)>> {
    let mut parsed: Vec<(PathBuf, photopush::PhotoMeta, i64)> = Vec::new();
    for path in files {
        match crate::photometa::meta_for_file(path) {
            Some((meta, size)) => parsed.push((path.clone(), meta, size)),
            None => progress(format!(
                "skipped (not a parsable JPEG/PNG): {}",
                path.display()
            )),
        }
    }
    anyhow::ensure!(!parsed.is_empty(), "no parsable jpg/png files selected");
    parsed.sort_by(|a, b| {
        a.1.created
            .partial_cmp(&b.1.created)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(parsed)
}

/// Push local JPEG/PNG files into the phone photo library.
/// Returns the remote paths assigned (e.g. /DCIM/100APPLE/IMG_0957.JPG).
/// Delete phone photos (locked surgery): files from DCIM and
/// every DB trace — album memberships, satellite rows (any table
/// carrying a `ZASSET` column), and the ZASSET rows themselves —
/// then album key-asset/count repair. Same-stem siblings (the
/// .MOV half of a live photo) are resolved and deleted together.
/// Files are removed after the database swap.
pub async fn delete_phone_photos(
    conn: &ConnectedDevice,
    state: &Path,
    dcim_paths: &[String],
    progress: &dyn Fn(String),
) -> Result<String> {
    let mut lock = SyncLock::acquire(conn).await?;
    let work = work_dir(state);
    let result = async {
        progress("Reading phone photo library…".into());
        let db = pull_photo_database(lock.afc(), &work).await?;
        let mut db_conn = Connection::open(&db)?;
        db_conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=OFF;")?;
        progress("Removing library entries…".into());
        let (summary, files, changed) = delete_assets(&mut db_conn, dcim_paths)?;
        if changed {
            progress("Writing updated library…".into());
        }
        db_conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        drop(db_conn);
        if changed {
            swap_photo_database(lock.afc(), &db).await?;
            let _ = std::fs::remove_file(albums_cache_path(state));
        }
        progress("Deleting files…".into());
        // Files after the swap: a failure here leaves orphan files
        // (recoverable) rather than DB rows pointing at nothing.
        let mut failed = 0usize;
        for f in &files {
            if lock.afc().remove(f).await.is_err() {
                failed += 1;
            }
            let aae = match f.rfind('.') {
                Some(i) => format!("{}.AAE", &f[..i]),
                None => format!("{f}.AAE"),
            };
            let _ = lock.afc().remove(&aae).await;
        }
        let summary = if failed > 0 {
            format!("{summary} ({failed} file(s) could not be removed)")
        } else {
            summary
        };
        let summary = if changed {
            format!("{summary} — force-quit and reopen Photos on the phone to update")
        } else {
            summary
        };
        progress(format!("{summary} (backup kept in {})", work.display()));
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

fn delete_assets(
    conn: &mut Connection,
    dcim_paths: &[String],
) -> Result<(String, Vec<String>, bool)> {
    // The device's Core Data change-journal triggers call
    // app-defined SQL functions only the real runtime registers;
    // stub them as no-ops so deletes run through the triggers
    // instead of failing with "no such function" (iPhoneMagic).
    for f in [
        "NSCoreDataDATriggerInsertUpdatedAffectedObjectValue",
        "NSCoreDataDATriggerUpdatedAffectedObjectValue",
        "NSCoreDataTriggerUpdateAffectedObjectValue",
    ] {
        let _ = conn.create_scalar_function(
            f,
            -1,
            rusqlite::functions::FunctionFlags::default(),
            |_| Ok::<i64, rusqlite::Error>(0),
        );
    }
    let tx = conn.transaction()?;
    // Resolve target assets (plus same-stem siblings: live pairs).
    let mut assets: Vec<(i64, String, String)> = Vec::new();
    for p in dcim_paths {
        let trimmed = p.trim_start_matches('/');
        let Some((dir, file)) = trimmed.rsplit_once('/') else {
            continue;
        };
        let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
        let mut stmt = tx.prepare(
            "SELECT Z_PK, ZDIRECTORY, ZFILENAME FROM ZASSET
             WHERE ZDIRECTORY = ?1 AND (ZFILENAME = ?2 OR ZFILENAME LIKE ?3 || '.%')",
        )?;
        let rows = stmt.query_map(rusqlite::params![dir, file, stem], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut found = Vec::new();
        for row in rows {
            found.push(row?);
        }
        if found.is_empty() {
            // Fallback: basename anywhere (directory formats vary;
            // some DCIM files have no library row at all yet).
            let mut stmt = tx.prepare(
                "SELECT Z_PK, ZDIRECTORY, ZFILENAME FROM ZASSET
                 WHERE ZFILENAME = ?1 COLLATE NOCASE OR ZFILENAME LIKE ?2 || '.%' COLLATE NOCASE",
            )?;
            let rows = stmt.query_map(rusqlite::params![file, stem], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                found.push(row?);
            }
        }
        for row in found {
            if !assets.iter().any(|a| a.0 == row.0) {
                assets.push(row);
            }
        }
    }
    if assets.is_empty() {
        // No library records (e.g. not-yet-indexed DCIM files):
        // still delete the requested files from the device.
        let files: Vec<String> = dcim_paths
            .iter()
            .map(|p| {
                if p.starts_with('/') {
                    p.clone()
                } else {
                    format!("/{p}")
                }
            })
            .collect();
        tx.commit()?;
        return Ok((
            format!(
                "removed {} file(s) from phone (no library record)",
                files.len()
            ),
            files,
            false,
        ));
    }
    let pks: Vec<i64> = assets.iter().map(|a| a.0).collect();
    let in_list = pks.iter().map(|_| "?").collect::<Vec<_>>().join(",");

    let membership = crate::photoschema::album_membership(&tx)?;
    let m_table = crate::photoschema::quote_ident(&membership.table);
    let m_album = crate::photoschema::quote_ident(&membership.album_column);
    let m_asset = crate::photoschema::quote_ident(&membership.asset_column);
    let m_order = crate::photoschema::quote_ident(&membership.order_column);

    // Albums losing members (for key-asset/count repair below).
    let mut affected: Vec<i64> = Vec::new();
    {
        let mut stmt = tx.prepare(&format!(
            "SELECT DISTINCT {m_album} FROM {m_table} WHERE {m_asset} IN ({in_list})"
        ))?;
        let rows =
            stmt.query_map(rusqlite::params_from_iter(pks.iter()), |r| r.get::<_, i64>(0))?;
        for row in rows {
            affected.push(row?);
        }
    }
    tx.execute(
        &format!("DELETE FROM {m_table} WHERE {m_asset} IN ({in_list})"),
        rusqlite::params_from_iter(pks.iter()),
    )?;

    // Satellite rows: every table carrying a ZASSET column.
    let tables: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };
    for t in tables {
        if t == "ZASSET" {
            continue;
        }
        let cols = crate::photoschema::table_columns(&tx, &t)?;
        if cols.iter().any(|c| c == "ZASSET") {
            tx.execute(
                &format!(
                    "DELETE FROM {} WHERE ZASSET IN ({})",
                    crate::photoschema::quote_ident(&t),
                    in_list
                ),
                rusqlite::params_from_iter(pks.iter()),
            )?;
        }
    }

    for album in &affected {
        for pk in &pks {
            crate::photoalbums::drop_key_asset(&tx, *album, *pk)?;
        }
        let first: Option<i64> = tx
            .query_row(
                &format!(
                    "SELECT {m_asset} FROM {m_table} WHERE {m_album} = ?1 ORDER BY {m_order} ASC LIMIT 1"
                ),
                rusqlite::params![album],
                |r| r.get(0),
            )
            .ok();
        if let Some(first) = first {
            crate::photoalbums::ensure_key_asset(&tx, *album, first)?;
        }
        crate::photoalbums::update_album_counts(&tx, *album)?;
    }

    tx.execute(
        &format!("DELETE FROM ZASSET WHERE Z_PK IN ({in_list})"),
        rusqlite::params_from_iter(pks.iter()),
    )?;

    let mut files: Vec<String> = assets.iter().map(|(_, d, f)| format!("/{d}/{f}")).collect();
    for p in dcim_paths {
        let f = if p.starts_with('/') {
            p.clone()
        } else {
            format!("/{p}")
        };
        if !files.contains(&f) {
            files.push(f);
        }
    }
    tx.commit()?;
    Ok((
        format!("removed {} photo(s) from phone", assets.len()),
        files,
        true,
    ))
}


// ---------------------------------------------------------------------------
// Directional phone <-> computer sync (additive, dedupe by name+size).
// ---------------------------------------------------------------------------

/// Direction of a photo sync (mirrors the GUI's SyncDirection;
/// kept here so the core library does not depend on `gui`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PhotoSyncDirection {
    PhoneToLocal,
    LocalToPhone,
    TwoWay,
}

/// A local file and a phone photo that are probably the same
/// picture (identical fingerprint: dimensions + capture time)
/// but NOT proven by the manifest/links. The wizard asks the
/// user to confirm these before treating them as one photo;
/// unconfirmed pairs transfer normally (both copies kept).
#[derive(Clone, Debug)]
pub struct ProbableMatch {
    pub local: PathBuf,
    pub local_name: String,
    /// DCIM path on the phone (no leading slash).
    pub phone_remote: String,
    pub phone_name: String,
    pub reason: String,
    /// True when the match is not one-to-one (several candidates).
    pub ambiguous: bool,
}

/// What a directional photo sync would transfer (computed without
/// changing either side; albums travel as local folders).
pub struct PhotoSyncPlan {
    /// (remote DCIM path, local destination) library downloads.
    pub pull: Vec<(String, PathBuf)>,
    /// Local library files to push (JPEG/PNG only, already parsed).
    pub push: Vec<PathBuf>,
    /// (remote, destination under Albums/<name>/, remote size) downloads.
    pub album_pull: Vec<(String, PathBuf, u64)>,
    /// (album name, local files) to push + link.
    pub album_push: Vec<(String, Vec<PathBuf>)>,
    /// (album name, existing phone paths) to link without copying.
    pub album_link: Vec<(String, Vec<String>)>,
    /// Library files already present on both sides.
    pub skipped_existing: usize,
    /// Local files not pushable yet (HEIC/video/non-JPEG-PNG).
    pub skipped_nonpushable: usize,
    /// Possible duplicates needing user confirmation (not in the
    /// manifest; fingerprint-only matches). Until confirmed they
    /// stay in the pull/push lists above.
    pub probable: Vec<ProbableMatch>,
}

fn media_key(name: &str, size: u64) -> (String, u64) {
    (name.to_ascii_lowercase(), size)
}

fn is_media_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        ".jpg", ".jpeg", ".png", ".heic", ".heif", ".mov", ".mp4", ".m4v", ".aae",
    ]
    .iter()
    .any(|e| lower.ends_with(e))
}

fn sanitize_album_folder(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':') { '_' } else { c })
        .collect();
    let t = cleaned.trim();
    if t.is_empty() {
        "Untitled".to_string()
    } else {
        t.to_string()
    }
}

/// (remote path, bucket, filename, size) for every DCIM file.
async fn list_phone_dcims(
    conn: &ConnectedDevice,
) -> Result<Vec<(String, String, String, u64)>> {
    let mut afc = crate::afc::open_conn(conn).await?;
    let buckets = afc.list_dir("DCIM").await?;
    let mut out = Vec::new();
    for bucket in buckets {
        if bucket.starts_with('.') {
            continue;
        }
        let remote_dir = format!("DCIM/{bucket}");
        let entries = match afc.list_dir(&remote_dir).await {
            Ok(e) => e,
            Err(_) => continue,
        };
        for name in entries {
            if name.starts_with('.') {
                continue;
            }
            let remote = format!("{remote_dir}/{name}");
            let Ok(si) = afc.stat_info(&remote).await else {
                continue;
            };
            if matches!(si.file_type.as_deref(), Some("S_IFDIR") | Some("Directory")) {
                continue;
            }
            out.push((remote, bucket.clone(), name, si.size.unwrap_or(0)));
        }
    }
    Ok(out)
}

/// Walk the local photos directory: library files plus album-folder
/// files grouped by folder name under `Albums/`.
fn walk_local_sync(
    photos_dir: &Path,
) -> (
    Vec<(PathBuf, String, u64)>,
    BTreeMap<String, Vec<(PathBuf, String, u64)>>,
) {
    let mut library = Vec::new();
    let mut albums: BTreeMap<String, Vec<(PathBuf, String, u64)>> = BTreeMap::new();
    let mut stack: Vec<PathBuf> = vec![photos_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if !is_media_name(&name) {
                continue;
            }
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            let rel = path.strip_prefix(photos_dir).unwrap_or(&path);
            let mut comps = rel.components();
            let first = comps.next().map(|c| c.as_os_str().to_string_lossy().to_string());
            if first.as_deref() == Some("Albums") {
                if let Some(folder) = comps.next() {
                    albums
                        .entry(folder.as_os_str().to_string_lossy().to_string())
                        .or_default()
                        .push((path, name, size));
                    continue;
                }
            }
            library.push((path, name, size));
        }
    }
    (library, albums)
}

/// Pushed-file manifest: local absolute path -> phone basename.
/// Push assigns fresh IMG_ numbers, so name dedupe alone would
/// re-push the same files on every sync; the manifest is the
/// durable identity link (like the music journal bindings).
fn manifest_path(state: &Path) -> PathBuf {
    work_dir(state).join("pushed-manifest.json")
}

fn load_manifest(state: &Path) -> std::collections::BTreeMap<String, String> {
    std::fs::read_to_string(manifest_path(state))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_manifest(state: &Path, manifest: &std::collections::BTreeMap<String, String>) {
    if let Ok(raw) = serde_json::to_string(manifest) {
        let _ = std::fs::write(manifest_path(state), raw);
    }
}

/// Local sync-state mirror DB (identity links + phone/album
/// snapshots). The durable form of the pushed-manifest: plans
/// dedupe against live snapshots + links instead of heuristics
/// alone, and album membership is known without guessing.
fn sync_db_path(state: &Path) -> PathBuf {
    state.join("sync-state.sqlite3")
}

fn open_sync_db(state: &Path) -> Result<Connection> {
    if let Some(parent) = sync_db_path(state).parent() {
        std::fs::create_dir_all(parent)?;
    }
    let conn = Connection::open(sync_db_path(state))?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS phone_assets (
            remote_path TEXT PRIMARY KEY, basename TEXT NOT NULL, size INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS links (
            local_path TEXT PRIMARY KEY, remote_path TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS album_members (
            album TEXT NOT NULL, remote_path TEXT NOT NULL,
            PRIMARY KEY (album, remote_path));",
    )?;
    // One-time manifest migration when links is empty.
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM links", [], |r| r.get(0))?;
    if n == 0 {
        for (local, base) in load_manifest(state) {
            let _ = conn.execute(
                "INSERT OR IGNORE INTO links (local_path, remote_path) VALUES (?1, ?2)",
                rusqlite::params![local, base],
            );
        }
    }
    Ok(conn)
}

fn load_links(conn: &Connection) -> std::collections::HashMap<String, String> {
    let Ok(mut stmt) = conn.prepare("SELECT local_path, remote_path FROM links") else {
        return Default::default();
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    }) else {
        return Default::default();
    };
    rows.filter_map(|r| r.ok()).collect()
}

fn record_links(state: &Path, pairs: &[(String, String)]) {
    if let Ok(conn) = open_sync_db(state) {
        for (local, remote) in pairs {
            let _ = conn.execute(
                "INSERT OR REPLACE INTO links (local_path, remote_path) VALUES (?1, ?2)",
                rusqlite::params![local, remote],
            );
        }
    }
}

fn record_pushed(
    state: &Path,
    parsed: &[(PathBuf, photopush::PhotoMeta, i64)],
    remote_paths: &[String],
) {
    if parsed.is_empty() || parsed.len() != remote_paths.len() {
        return;
    }
    let mut manifest = load_manifest(state);
    for ((local, _, _), remote) in parsed.iter().zip(remote_paths.iter()) {
        if let Some(base) = remote.rsplit('/').next() {
            manifest.insert(local.to_string_lossy().to_string(), base.to_string());
        }
    }
    save_manifest(state, &manifest);
    let pairs: Vec<(String, String)> = parsed
        .iter()
        .zip(remote_paths.iter())
        .map(|((local, _, _), remote)| (local.to_string_lossy().to_string(), remote.clone()))
        .collect();
    record_links(state, &pairs);
}

/// One phone photo's fingerprint from Photos.sqlite.
struct PhoneFingerprint {
    filename: String,
    directory: String,
    width: i64,
    height: i64,
    created: f64,
}

/// Pure match: phone rows with the same dimensions and capture
/// time (±2s) as the local file, whose file really exists in
/// DCIM. This is only probable evidence (the manifest is the
/// confident check), so callers must surface it to the user.
fn probable_for_local<'a>(
    meta: &crate::photometa::PhotoMeta,
    rows: &'a [PhoneFingerprint],
    phone_basenames: &HashSet<String>,
) -> Vec<&'a PhoneFingerprint> {
    rows.iter()
        .filter(|r| {
            r.width == meta.width
                && r.height == meta.height
                && (r.created - meta.created).abs() <= 2.0
                && phone_basenames.contains(&r.filename.to_ascii_lowercase())
        })
        .collect()
}

/// Fingerprint-only duplicate candidates for local files the
/// manifest cannot prove are on the phone (e.g. pushed before
/// the manifest existed, renamed by the phone on import).
/// Nothing is recorded here: the user confirms each pair in the
/// wizard, and only then does it enter the manifest/links.
async fn probable_matches(
    conn: &ConnectedDevice,
    state: &Path,
    local_files: &[(PathBuf, String, u64)],
    phone: &[(String, String, String, u64)],
) -> Result<Vec<ProbableMatch>> {
    let phone_basenames: HashSet<String> = phone
        .iter()
        .map(|(_, _, n, _)| n.to_ascii_lowercase())
        .collect();
    let size_by_remote: std::collections::HashMap<String, u64> = phone
        .iter()
        .map(|(r, _, _, sz)| (r.trim_start_matches('/').to_string(), *sz))
        .collect();
    let mut afc = crate::afc::open_conn(conn).await?;
    let db = pull_photo_database(&mut afc, &work_dir(state)).await?;
    let conn_db = Connection::open(&db)?;
    let mut stmt = conn_db.prepare(
        "SELECT ZFILENAME, ZDIRECTORY, ZWIDTH, ZHEIGHT, ZDATECREATED FROM ZASSET
         WHERE ZDIRECTORY LIKE 'DCIM/%'",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(PhoneFingerprint {
            filename: r.get(0)?,
            directory: r.get(1)?,
            width: r.get(2)?,
            height: r.get(3)?,
            created: r.get(4)?,
        })
    })?;
    let rows: Vec<PhoneFingerprint> =
        rows.collect::<std::result::Result<Vec<_>, _>>()?;
    drop(stmt);
    let mut out: Vec<ProbableMatch> = Vec::new();
    for (path, name, size) in local_files {
        if name.to_ascii_lowercase().ends_with(".aae") {
            continue;
        }
        let Some((meta, _)) = crate::photometa::meta_for_file(path) else {
            continue;
        };
        let matches = probable_for_local(&meta, &rows, &phone_basenames);
        let match_count = matches.len();
        let ambiguous_local = match_count > 1;
        for row in matches {
            let remote = format!(
                "{}/{}",
                row.directory.trim_start_matches('/'),
                row.filename
            );
            let mut reason = if size_by_remote.get(&remote) == Some(size) {
                format!(
                    "identical size, dimensions ({}x{}) and capture time",
                    meta.width, meta.height
                )
            } else {
                format!(
                    "same dimensions ({}x{}) and capture time",
                    meta.width, meta.height
                )
            };
            if ambiguous_local {
                reason.push_str(&format!(" · {} phone photos match", match_count));
            }
            out.push(ProbableMatch {
                local: path.clone(),
                local_name: name.clone(),
                phone_remote: remote,
                phone_name: row.filename.clone(),
                reason,
                ambiguous: ambiguous_local,
            });
        }
    }
    // A phone photo matching several local files is ambiguous too.
    let mut counts: std::collections::HashMap<String, usize> = Default::default();
    for m in &out {
        *counts.entry(m.phone_remote.clone()).or_default() += 1;
    }
    for m in &mut out {
        if counts.get(m.phone_remote.as_str()).copied().unwrap_or(0) > 1 {
            m.ambiguous = true;
            m.reason.push_str(" · matches several local files");
        }
    }
    Ok(out)
}

/// Record user-confirmed probable matches in the manifest/links
/// (the confident identity record) before planning transfers, so
/// the sync then treats them as already in sync: no re-upload,
/// no re-download, album membership links resolve via manifest.
fn record_confirmed_links(state: &Path, confirmed: &[(PathBuf, String)]) {
    if confirmed.is_empty() {
        return;
    }
    let mut manifest = load_manifest(state);
    for (local, remote) in confirmed {
        if let Some(base) = remote.rsplit('/').next() {
            manifest.insert(local.to_string_lossy().to_string(), base.to_string());
        }
    }
    save_manifest(state, &manifest);
    let pairs: Vec<(String, String)> = confirmed
        .iter()
        .map(|(l, r)| (l.to_string_lossy().to_string(), r.clone()))
        .collect();
    record_links(state, &pairs);
}

/// Compute a directional sync plan (no transfers performed).
pub async fn plan_sync(
    conn: &ConnectedDevice,
    state: &Path,
    photos_dir: &Path,
    dir: PhotoSyncDirection,
    include_albums: bool,
) -> Result<PhotoSyncPlan> {
    use PhotoSyncDirection;
    let phone = list_phone_dcims(conn).await?;
    let phone_keys: HashSet<(String, u64)> = phone
        .iter()
        .map(|(_, _, n, s)| media_key(n, *s))
        .collect();
    let by_remote: std::collections::HashMap<&str, (&String, u64)> = phone
        .iter()
        .map(|(r, _, n, s)| (r.as_str(), (n, *s)))
        .collect();
    let (local_lib, local_albums) = walk_local_sync(photos_dir);
    let local_keys: HashSet<(String, u64)> = local_lib
        .iter()
        .map(|(_, n, s)| media_key(n, *s))
        .collect();
    let manifest = load_manifest(state);
    let phone_basenames: HashSet<String> = phone
        .iter()
        .map(|(_, _, n, _)| n.to_ascii_lowercase())
        .collect();
    // Files pushed before the manifest existed are NOT silently
    // seeded any more: they surface as probable matches below and
    // the user confirms them in the wizard preview.
    // Mirror DB: refresh the phone snapshot, then consult links.
    let sync_db = open_sync_db(state).ok();
    if let Some(db) = &sync_db {
        let _ = db.execute("DELETE FROM phone_assets", []);
        for (remote, _, name, size) in &phone {
            let _ = db.execute(
                "INSERT OR REPLACE INTO phone_assets (remote_path, basename, size)
                 VALUES (?1, ?2, ?3)",
                rusqlite::params![remote, name, *size as i64],
            );
        }
    }
    let links: std::collections::HashMap<String, String> = sync_db
        .as_ref()
        .map(load_links)
        .unwrap_or_default();
    let phone_remotes: HashSet<&str> = phone.iter().map(|(r, _, _, _)| r.as_str()).collect();
    // Phone basenames any local file is already linked to (pushed
    // under a fresh IMG_ name): pulls must not re-download them.
    let manifest_targets: HashSet<String> = manifest
        .values()
        .chain(links.values())
        .map(|v| {
            v.rsplit('/')
                .next()
                .unwrap_or(v)
                .to_ascii_lowercase()
        })
        .collect();
    let on_phone_by_manifest = |local: &Path| -> bool {
        let key = local.to_string_lossy().to_string();
        if let Some(remote) = links.get(&key) {
            return phone_remotes.contains(remote.as_str())
                || phone_basenames
                    .contains(&remote.rsplit('/').next().unwrap_or(remote).to_ascii_lowercase());
        }
        manifest
            .get(&key)
            .map(|base| phone_basenames.contains(&base.to_ascii_lowercase()))
            .unwrap_or(false)
    };

    // Probable duplicates: local files the manifest cannot prove
    // are on the phone, but whose fingerprint matches a phone
    // photo. Shown to the user for confirmation; until confirmed
    // they remain in the pull/push lists (both copies transfer).
    let probable: Vec<ProbableMatch> = {
        let phone_sizes: HashSet<u64> = phone.iter().map(|(_, _, _, s)| *s).collect();
        let has_candidates = local_lib
            .iter()
            .chain(local_albums.values().flatten())
            .any(|(p, n, sz)| {
                !phone_keys.contains(&media_key(n, *sz))
                    && !on_phone_by_manifest(p)
                    && phone_sizes.contains(sz)
            });
        if has_candidates {
            let all_local: Vec<(PathBuf, String, u64)> = local_lib
                .iter()
                .cloned()
                .chain(local_albums.values().flatten().cloned())
                .collect();
            probable_matches(conn, state, &all_local, &phone)
                .await
                .unwrap_or_default()
        } else {
            Vec::new()
        }
    };

    let want_pull = matches!(dir, PhotoSyncDirection::PhoneToLocal | PhotoSyncDirection::TwoWay);
    let want_push = matches!(dir, PhotoSyncDirection::LocalToPhone | PhotoSyncDirection::TwoWay);

    let mut plan = PhotoSyncPlan {
        pull: Vec::new(),
        push: Vec::new(),
        album_pull: Vec::new(),
        album_push: Vec::new(),
        album_link: Vec::new(),
        skipped_existing: local_lib
            .iter()
            .filter(|(p, n, s)| {
                phone_keys.contains(&media_key(n, *s)) || on_phone_by_manifest(p)
            })
            .count(),
        skipped_nonpushable: 0,
        probable,
    };

    if want_pull {
        for (remote, _bucket, name, size) in &phone {
            if !local_keys.contains(&media_key(name, *size))
                && !manifest_targets.contains(&name.to_ascii_lowercase())
            {
                plan.pull
                    .push((remote.clone(), photos_dir.join("Photos").join(name)));
            }
        }
    }
    if want_push {
        for (path, name, size) in &local_lib {
            if phone_keys.contains(&media_key(name, *size)) || on_phone_by_manifest(path) {
                continue;
            }
            if name.to_ascii_lowercase().ends_with(".aae") {
                continue; // sidecar companion; travels only with its photo's pull
            }
            if crate::photometa::meta_for_file(path).is_some() {
                plan.push.push(path.clone());
            } else {
                plan.skipped_nonpushable += 1;
            }
        }
    }

    if include_albums {
        let albums = list_albums(conn, state).await?;
        // Refresh the album-membership mirror; links already
        // mirrored are skipped when planning album_link entries.
        let mirrored_members: std::collections::HashMap<String, HashSet<String>> =
            match &sync_db {
                Some(db) => {
                    let _ = db.execute("DELETE FROM album_members", []);
                    for album in &albums {
                        for member in &album.members {
                            let _ = db.execute(
                                "INSERT OR IGNORE INTO album_members (album, remote_path)
                                 VALUES (?1, ?2)",
                                rusqlite::params![
                                    sanitize_album_folder(&album.title),
                                    member.trim_start_matches('/')
                                ],
                            );
                        }
                    }
                    let mut map: std::collections::HashMap<String, HashSet<String>> =
                        Default::default();
                    if let Ok(mut stmt) =
                        db.prepare("SELECT album, remote_path FROM album_members")
                    {
                        if let Ok(rows) = stmt.query_map([], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                        }) {
                            for row in rows.flatten() {
                                map.entry(row.0).or_default().insert(row.1);
                            }
                        }
                    }
                    map
                }
                None => Default::default(),
            };
        if want_pull {
            for album in &albums {
                let folder_name = sanitize_album_folder(&album.title);
                let folder = photos_dir.join("Albums").join(&folder_name);
                let have: HashSet<(String, u64)> = local_albums
                    .get(&folder_name)
                    .map(|v| v.iter().map(|(_, n, s)| media_key(n, *s)).collect())
                    .unwrap_or_default();
                for member in &album.members {
                    let Some((name, size)) = by_remote.get(member.trim_start_matches('/')) else {
                        continue;
                    };
                    if !have.contains(&media_key(name, *size)) {
                        plan.album_pull.push((member.clone(), folder.join(name), *size));
                    }
                }
            }
        }
        if want_push {
            let by_key: std::collections::HashMap<(String, u64), String> = phone
                .iter()
                .map(|(r, _, n, sz)| (media_key(n, *sz), r.clone()))
                .collect();
            let by_basename: std::collections::HashMap<String, String> = phone
                .iter()
                .map(|(r, _, n, _)| (n.to_ascii_lowercase(), r.clone()))
                .collect();
            for (folder, files) in &local_albums {
                let mut pushable: Vec<PathBuf> = Vec::new();
                let mut links: Vec<String> = Vec::new();
                for (path, name, size) in files {
                    if name.to_ascii_lowercase().ends_with(".aae") {
                        continue;
                    }
                    if let Some(remote) = by_key.get(&media_key(name, *size)) {
                        links.push(remote.clone());
                    } else if let Some(base) =
                        manifest.get(&path.to_string_lossy().to_string())
                    {
                        match by_basename.get(&base.to_ascii_lowercase()) {
                            Some(remote) => links.push(remote.clone()),
                            None if crate::photometa::meta_for_file(path).is_some() => {
                                pushable.push(path.clone())
                            }
                            None => plan.skipped_nonpushable += 1,
                        }
                    } else if crate::photometa::meta_for_file(path).is_some() {
                        pushable.push(path.clone());
                    } else {
                        plan.skipped_nonpushable += 1;
                    }
                }
                if !pushable.is_empty() {
                    plan.album_push.push((folder.clone(), pushable));
                }
                links.retain(|remote| {
                    !mirrored_members
                        .get(folder)
                        .map(|set| set.contains(remote))
                        .unwrap_or(false)
                });
                if !links.is_empty() {
                    plan.album_link.push((folder.clone(), links));
                }
            }
        }
    }
    Ok(plan)
}

/// Execute a directional photo sync (additive; dedupe by
/// manifest/links first, then name+size). `confirmed` holds the
/// user-approved probable matches (local path, phone DCIM path):
/// they are recorded in the manifest first, so the plan treats
/// them as already in sync and makes no copies for them.
pub async fn sync_photos(
    conn: &ConnectedDevice,
    state: &Path,
    photos_dir: &Path,
    dir: PhotoSyncDirection,
    include_albums: bool,
    confirmed: &[(PathBuf, String)],
    cancel: &AtomicBool,
    progress: &dyn Fn(String),
) -> Result<String> {
    if !confirmed.is_empty() {
        record_confirmed_links(state, confirmed);
        progress(format!(
            "linked {} confirmed possible duplicate(s) in the sync memory — no copies made for those",
            confirmed.len()
        ));
    }
    let plan = plan_sync(conn, state, photos_dir, dir, include_albums).await?;
    let total_pull = plan.pull.len() + plan.album_pull.len();
    let mut pulled = 0usize;
    // Album-folder copies hard-link into Photos/ when the same
    // file (name+size) is already there instead of re-downloading.
    let photos_dir_files: std::collections::HashMap<String, PathBuf> = {
        let mut map = std::collections::HashMap::new();
        if let Ok(rd) = std::fs::read_dir(photos_dir.join("Photos")) {
            for e in rd.flatten() {
                map.insert(e.file_name().to_string_lossy().to_lowercase(), e.path());
            }
        }
        map
    };
    for (remote, dest) in plan.pull.iter().map(|(r, d)| (r, d)).chain(
        plan.album_pull
            .iter()
            .map(|(r, d, _)| (r, d)),
    ) {
        if cancel.load(Ordering::Relaxed) {
            anyhow::bail!("sync failed: cancelled by user");
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let name = remote.rsplit('/').next().unwrap_or(remote);
        progress(format!(
            "downloading {name} ({}/{})",
            pulled + 1,
            total_pull
        ));
        let in_albums = dest
            .parent()
            .and_then(|parent| parent.parent())
            .map(|gp| {
                gp.file_name()
                    .map(|f| f.to_string_lossy() == "Albums")
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        let linked = in_albums
            && photos_dir_files
                .get(&name.to_ascii_lowercase())
                .map(|src| {
                    std::fs::metadata(src).map(|m| m.len()).unwrap_or(0) == plan
                        .album_pull
                        .iter()
                        .find(|(r, d, _)| r == remote && d == dest)
                        .map(|(_, _, sz)| *sz)
                        .unwrap_or(0)
                        && std::fs::hard_link(src, dest).is_ok()
                })
                .unwrap_or(false);
        if !linked {
            crate::afc::download_file_to(conn, remote, dest).await?;
        }
        pulled += 1;
    }
    let mut pushed = 0usize;
    if !plan.push.is_empty() {
        pushed = push_photos(conn, state, &plan.push, progress).await?.len();
    }
    let mut album_pushed = 0usize;
    if !plan.album_push.is_empty() {
        album_pushed = push_albums_single_session(conn, state, &plan.album_push, progress).await?;
    }
    let mut album_linked = 0usize;
    if !plan.album_link.is_empty() {
        album_linked = link_existing_into_albums(conn, state, &plan.album_link, progress).await?;
    }
    Ok(format!(
        "sync done: downloaded {pulled} photo(s), copied up {pushed},          album photos down {} / up {} ({} linked), {} already on both sides (skipped),          {} not pushable yet (JPEG/PNG only)",
        plan.album_pull.len(),
        album_pushed,
        album_linked,
        plan.skipped_existing,
        plan.skipped_nonpushable,
    ))
}

fn find_or_create_album(db_conn: &Connection, name: &str) -> Result<i64> {
    match db_conn.query_row(
        "SELECT Z_PK FROM ZGENERICALBUM WHERE lower(ZTITLE) = lower(?1)
         AND COALESCE(ZKIND, 0) = 2 AND COALESCE(ZTRASHEDSTATE, 0) = 0 LIMIT 1",
        rusqlite::params![name],
        |r| r.get::<_, i64>(0),
    ) {
        Ok(id) => Ok(id),
        Err(_) => crate::photoalbums::create_album_id(db_conn, name),
    }
}

/// Link already-on-phone photos into albums (no uploads), inside
/// one locked session. Used for album-folder files that exist
/// on the phone but are not yet album members.
async fn link_existing_into_albums(
    conn: &ConnectedDevice,
    state: &Path,
    album_link: &[(String, Vec<String>)],
    progress: &dyn Fn(String),
) -> Result<usize> {
    let mut lock = SyncLock::acquire(conn).await?;
    let work = work_dir(state);
    let result = async {
        let db = pull_photo_database(lock.afc(), &work).await?;
        let db_conn = Connection::open(&db)?;
        db_conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=OFF;")?;
        let mut linked = 0usize;
        for (name, paths) in album_link {
            let album_id = find_or_create_album(&db_conn, name)?;
            let msg =
                crate::photoalbums::change_album_membership(&db_conn, album_id, paths, true)?;
            progress(msg);
            linked += paths.len();
        }
        db_conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        drop(db_conn);
        swap_photo_database(lock.afc(), &db).await?;
        let _ = std::fs::remove_file(albums_cache_path(state));
        Ok(linked)
    }
    .await;
    finish_result(result, lock.finish().await)
}

/// Push every album folder's new files and link them into the
/// matching phone albums, all inside one locked session.
async fn push_albums_single_session(
    conn: &ConnectedDevice,
    state: &Path,
    album_push: &[(String, Vec<PathBuf>)],
    progress: &dyn Fn(String),
) -> Result<usize> {
    let mut parsed: Vec<(PathBuf, photopush::PhotoMeta, i64)> = Vec::new();
    let mut owners: Vec<String> = Vec::new();
    for (name, files) in album_push {
        for f in files {
            match crate::photometa::meta_for_file(f) {
                Some((meta, size)) => {
                    parsed.push((f.clone(), meta, size));
                    owners.push(name.clone());
                }
                None => progress(format!(
                    "skipped (not a parsable JPEG/PNG): {}",
                    f.display()
                )),
            }
        }
    }
    if parsed.is_empty() {
        return Ok(0);
    }
    let pushed = parsed.len();
    let mut lock = SyncLock::acquire(conn).await?;
    let work = work_dir(state);
    let result = push_locked(lock.afc(), &work, &parsed, progress, |db_conn, photos| {
        let mut by_album: std::collections::HashMap<String, Vec<String>> =
            Default::default();
        for (i, photo) in photos.iter().enumerate() {
            by_album
                .entry(owners[i].clone())
                .or_default()
                .push(format!("{DCIM_APPLE}/{}", photo.filename));
        }
        for (name, paths) in by_album {
            let album_id = find_or_create_album(db_conn, &name)?;
            crate::photoalbums::change_album_membership(db_conn, album_id, &paths, true)?;
        }
        Ok(())
    })
    .await;
    let paths = finish_result(result, lock.finish().await)?;
    record_pushed(state, &parsed, &paths);
    Ok(pushed)
}

pub async fn push_photos(
    conn: &ConnectedDevice,
    state: &Path,
    files: &[PathBuf],
    progress: &dyn Fn(String),
) -> Result<Vec<String>> {
    let parsed = parse_local_files(files, progress)?;
    let mut lock = SyncLock::acquire(conn).await?;
    let work = work_dir(state);
    let result = push_locked(&mut lock.afc, &work, &parsed, progress, |_, _| Ok(())).await;
    let result = finish_result(result, lock.finish().await);
    if let Ok(paths) = &result {
        record_pushed(state, &parsed, paths);
    }
    result
}

/// Push local files into the library AND link them into a phone
/// album (existing or newly created) in one locked session.
pub async fn push_and_add_to_album(
    conn: &ConnectedDevice,
    state: &Path,
    files: &[PathBuf],
    target: &AlbumTarget,
    progress: &dyn Fn(String),
) -> Result<String> {
    let parsed = parse_local_files(files, progress)?;
    let mut lock = SyncLock::acquire(conn).await?;
    let work = work_dir(state);
    let target = target.clone();
    let result = push_locked(
        &mut lock.afc,
        &work,
        &parsed,
        progress,
        |db_conn, photos| {
            let album_id = match &target {
                AlbumTarget::Existing(id) => *id,
                AlbumTarget::New(title) => photoalbums::create_album_id(db_conn, title)?,
            };
            let paths: Vec<String> = photos
                .iter()
                .map(|p| format!("{DCIM_APPLE}/{}", p.filename))
                .collect();
            let msg = photoalbums::change_album_membership(db_conn, album_id, &paths, true)?;
            progress(msg);
            Ok(())
        },
    )
    .await;
    let paths = finish_result(result, lock.finish().await)?;
    Ok(format!(
        "pushed {} photo(s) into album — force-quit and reopen Photos on the phone to update",
        paths.len()
    ))
}

#[cfg(test)]
mod tests {
    use super::super::photoalbums::*;
    use rusqlite::Connection;

    fn fixture_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE ZGENERICALBUM (
                Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER,
                ZTITLE TEXT, ZUUID TEXT, ZCLOUDGUID TEXT,
                ZKIND INTEGER, ZTRASHEDSTATE INTEGER,
                ZCACHEDCOUNT INTEGER, ZCACHEDPHOTOSCOUNT INTEGER,
                ZCACHEDVIDEOSCOUNT INTEGER, ZCLOUDDELETESTATE INTEGER,
                ZCLOUDLOCALSTATE INTEGER, ZISPINNED INTEGER,
                ZISPROTOTYPE INTEGER, ZPENDINGITEMSCOUNT INTEGER,
                ZCREATIONDATE REAL, ZLASTMODIFIEDDATE REAL,
                ZSTARTDATE REAL, ZENDDATE REAL, ZCLOUDCREATIONDATE REAL,
                ZTRASHEDDATE REAL, ZPARENTFOLDER INTEGER,
                ZCUSTOMKEYASSET INTEGER
             );
             CREATE TABLE Z_PRIMARYKEY (Z_ENT INTEGER, Z_NAME TEXT, Z_MAX INTEGER);
             CREATE TABLE ZASSET (Z_PK INTEGER PRIMARY KEY, ZDIRECTORY TEXT, ZFILENAME TEXT);
             CREATE TABLE Z_33ASSETS (
                Z_33ALBUMS INTEGER, Z_3ASSETS INTEGER, Z_FOK_3ASSETS INTEGER
             );
             CREATE TABLE ZALBUMLIST (
                Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER,
                ZIDENTIFIER INTEGER, ZNEEDSREORDERINGNUMBER INTEGER, ZUUID TEXT
             );
             CREATE TABLE Z_33ALBUMLISTS (
                Z_33ALBUMS INTEGER, Z_2ALBUMLISTS INTEGER, Z_FOK_33ALBUMS INTEGER
             );
             CREATE TABLE Z_33KEYASSETS (
                Z_33ALBUMSBEINGKEYASSETS INTEGER, Z_3KEYASSETS INTEGER,
                Z_FOK_3KEYASSETS INTEGER
             );
             INSERT INTO ZALBUMLIST VALUES (3, 2, 16, 0, NULL, 'LIST-UUID');
             INSERT INTO Z_33ALBUMLISTS VALUES (1, 3, 40960);
             INSERT INTO ZGENERICALBUM (Z_PK, Z_ENT, Z_OPT, ZTITLE, ZKIND, ZTRASHEDSTATE, ZPARENTFOLDER)
                 VALUES (1, 33, 1, 'Template', 2, 0, 22);
             INSERT INTO Z_PRIMARYKEY VALUES (33, 'GenericAlbum', 1);
             INSERT INTO ZASSET VALUES (10, 'DCIM/100APPLE', 'IMG_0001.JPG');
             INSERT INTO ZASSET VALUES (11, 'DCIM/100APPLE', 'IMG_0002.JPG');",
        )
        .unwrap();
        conn
    }

    #[test]
    fn probable_for_local_matches_dims_and_time_only() {
        use super::{probable_for_local, PhoneFingerprint};
        use std::collections::HashSet;
        let meta = crate::photometa::PhotoMeta {
            width: 4032,
            height: 3024,
            orientation: 1,
            duration: 0.0,
            created: 700_000_000.0,
            exif_ts: None,
        };
        let rows = vec![
            PhoneFingerprint { filename: "IMG_1000.JPG".into(), directory: "DCIM/100APPLE".into(), width: 4032, height: 3024, created: 700_000_001.0 },
            PhoneFingerprint { filename: "IMG_1001.JPG".into(), directory: "DCIM/100APPLE".into(), width: 4032, height: 3024, created: 700_001_000.0 },
            PhoneFingerprint { filename: "IMG_1002.JPG".into(), directory: "DCIM/100APPLE".into(), width: 1920, height: 1080, created: 700_000_000.0 },
            PhoneFingerprint { filename: "IMG_1003.JPG".into(), directory: "DCIM/100APPLE".into(), width: 4032, height: 3024, created: 700_000_000.0 },
        ];
        let basenames: HashSet<String> = ["img_1000.jpg", "img_1001.jpg", "img_1002.jpg"]
            .iter().map(|x| x.to_string()).collect();
        let m = probable_for_local(&meta, &rows, &basenames);
        // IMG_1000 (time match, file exists); IMG_1001 wrong time;
        // IMG_1002 wrong dims; IMG_1003 not in DCIM listing.
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].filename, "IMG_1000.JPG");
    }

    #[test]
    fn create_list_add_remove_delete_roundtrip() {
        let conn = fixture_db();
        let msg = create_album(&conn, "Trips").unwrap();
        assert!(msg.contains("created album 'Trips'"), "{msg}");
        assert!(create_album(&conn, "trips").is_err(), "duplicate rejected");

        let albums = list_albums(&conn).unwrap();
        let trips = albums.iter().find(|a| a.title == "Trips").unwrap();
        assert_eq!(trips.count, 0);
        let id = trips.id;
        // creation links the album into list 3 at max order + 1024
        let (list_pk, fok): (i64, i64) = conn
            .query_row(
                "SELECT Z_2ALBUMLISTS, Z_FOK_33ALBUMS FROM Z_33ALBUMLISTS WHERE Z_33ALBUMS = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((list_pk, fok), (3, 40960 + 1024));
        // parent folder inherited from the template (My Albums = 22)
        let parent: Option<i64> = conn
            .query_row(
                "SELECT ZPARENTFOLDER FROM ZGENERICALBUM WHERE Z_PK = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(parent, Some(22));

        let msg = change_album_membership(
            &conn,
            id,
            &["/DCIM/100APPLE/IMG_0001.JPG".into()],
            true,
        )
        .unwrap();
        assert!(msg.contains("linked 1"), "{msg}");
        let msg = change_album_membership(
            &conn,
            id,
            &["/DCIM/100APPLE/IMG_0001.JPG".into()],
            true,
        )
        .unwrap();
        assert!(msg.contains("skipped 1"), "{msg}");

        let albums = list_albums(&conn).unwrap();
        let trips = albums.iter().find(|a| a.id == id).unwrap();
        assert_eq!(trips.count, 1);
        assert_eq!(trips.members, vec!["/DCIM/100APPLE/IMG_0001.JPG"]);
        // linked asset also registered as a key (cover) asset
        let keys: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM Z_33KEYASSETS WHERE Z_33ALBUMSBEINGKEYASSETS = ?1 AND Z_3KEYASSETS = 10",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(keys, 1);

        let msg = change_album_membership(
            &conn,
            id,
            &["/DCIM/100APPLE/IMG_0001.JPG".into()],
            false,
        )
        .unwrap();
        assert!(msg.contains("removed 1"), "{msg}");
        assert_eq!(
            list_albums(&conn).unwrap().iter().find(|a| a.id == id).unwrap().count,
            0
        );
        let keys: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM Z_33KEYASSETS WHERE Z_33ALBUMSBEINGKEYASSETS = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(keys, 0, "key asset removed with membership");

        let msg = delete_album(&conn, id).unwrap();
        let joins: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM Z_33ALBUMLISTS WHERE Z_33ALBUMS = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(joins, 0, "album-list join removed with the album");
        assert!(msg.contains("deleted album 'Trips'"), "{msg}");
        assert!(list_albums(&conn).unwrap().iter().all(|a| a.id != id));
    }
}

#[cfg(test)]
mod delete_tests {
    use super::*;

    #[test]
    fn delete_assets_removes_memberships_satellites_and_repairs_keys() {
        let path = std::env::temp_dir().join(format!(
            "photo-delete-test-{}.sqlitedb",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let mut conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE ZASSET (Z_PK INTEGER PRIMARY KEY, ZDIRECTORY TEXT, ZFILENAME TEXT);
             CREATE TABLE Z_34ASSETS (Z_34ALBUMS INTEGER, Z_3ASSETS INTEGER, Z_FOK_34ASSETS INTEGER);
             CREATE TABLE Z_34KEYASSETS (Z_34ALBUMSBEINGKEYASSETS INTEGER, Z_34KEYASSETS INTEGER, Z_FOK_34KEYASSETS INTEGER);
             CREATE TABLE ZADDITIONALASSETKEYVALUE (ZASSET INTEGER, ZKEY TEXT);
             CREATE TABLE ZGENERICALBUM (Z_PK INTEGER PRIMARY KEY, ZCACHEDCOUNT INTEGER,
                ZCACHEDPHOTOSCOUNT INTEGER, ZCACHEDVIDEOSCOUNT INTEGER, Z_OPT INTEGER,
                ZLASTMODIFIEDDATE REAL);
             INSERT INTO ZASSET VALUES
                (1, 'DCIM/100APPLE', 'IMG_0001.JPG'),
                (2, 'DCIM/100APPLE', 'IMG_0001.MOV'),
                (3, 'DCIM/100APPLE', 'IMG_0002.JPG');
             INSERT INTO ZGENERICALBUM (Z_PK) VALUES (10);
             INSERT INTO Z_34ASSETS VALUES (10, 1, 0), (10, 3, 1024);
             INSERT INTO Z_34KEYASSETS VALUES (10, 1, 0);
             INSERT INTO ZADDITIONALASSETKEYVALUE VALUES (1, 'k'), (3, 'k');",
        )
        .unwrap();

        let (summary, files, changed) =
            delete_assets(&mut conn, &["/DCIM/100APPLE/IMG_0001.JPG".to_string()]).unwrap();
        assert!(changed);
        assert!(summary.contains("removed 2 photo"), "{summary}");
        assert_eq!(files.len(), 2);

        let left: Vec<i64> = conn
            .prepare("SELECT Z_PK FROM ZASSET ORDER BY Z_PK")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(left, vec![3]);

        let members: Vec<i64> = conn
            .prepare("SELECT Z_3ASSETS FROM Z_34ASSETS ORDER BY Z_FOK_34ASSETS")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(members, vec![3]);

        let keys: Vec<i64> = conn
            .prepare("SELECT Z_34KEYASSETS FROM Z_34KEYASSETS")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(keys, vec![3]);

        let sat: i64 = conn
            .query_row("SELECT COUNT(*) FROM ZADDITIONALASSETKEYVALUE WHERE ZASSET = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sat, 0);
        let count: i64 = conn
            .query_row("SELECT ZCACHEDCOUNT FROM ZGENERICALBUM WHERE Z_PK = 10", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
        let _ = std::fs::remove_file(&path);
    }
}
