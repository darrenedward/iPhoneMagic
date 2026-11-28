//! Camera roll: walk /DCIM to list/pull (iPhone -> PC) and push (PC -> iPhone).

use idevice::services::afc::opcode::AfcFopenMode;
use idevice::services::afc::AfcClient;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const DCIM_ROOT: &str = "/DCIM";

/// The `photos` subcommand body.
pub async fn run(
    list: bool,
    albums: bool,
    album_create: Option<String>,
    album_delete: Option<i64>,
    restore_database: Option<PathBuf>,
    album_add: Option<i64>,
    album_remove: Option<i64>,
    push: Option<PathBuf>,
    out: PathBuf,
    skip_existing: bool,
    progress: bool,
    files: Vec<String>,
) -> anyhow::Result<()> {
    let link = crate::device::find_device().await?;
    let mut afc = crate::device::afc(&link).await?;
    if let Some(title) = album_create {
        return mutate_album(&link, &mut afc, AlbumMutation::Create(title)).await;
    }
    if let Some(id) = album_delete {
        return mutate_album(&link, &mut afc, AlbumMutation::Delete(id)).await;
    }
    if let Some(file) = restore_database {
        return restore_database_file(&link, &mut afc, &file).await;
    }
    if let Some(id) = album_add {
        return mutate_album(&link, &mut afc, AlbumMutation::Add(id, files)).await;
    }
    if let Some(id) = album_remove {
        return mutate_album(&link, &mut afc, AlbumMutation::Remove(id, files)).await;
    }
    if albums {
        return list_albums(&mut afc).await;
    }
    if let Some(dir) = push {
        let mut np = crate::device::notification_proxy(&link).await?;
        crate::device::post_sync_started(&mut np).await;
        let work = std::path::PathBuf::from("iphonemagic-photos-work");
        let selected = files.iter().map(PathBuf::from).collect::<Vec<_>>();
        let selected = (!selected.is_empty()).then_some(selected);
        let n = crate::photopush::push_dir(&mut afc, &dir, &work, selected.as_deref(), progress)
            .await?;
        crate::device::post_sync_finished(&mut np).await;
        println!(
            "pushed {n} photo(s). Open Photos on the phone; if nothing appears,\n\
             force-quit Photos once (or reboot) — the library re-reads on cold start.\n\
             New tiles may show blank gray for a minute until the photo daemon\n\
             generates thumbnails; that is normal."
        );
        println!(
            "a pre-push database copy is kept at {}",
            work.join("Photos.sqlite.backup").display()
        );
        return Ok(());
    }
    let entries = walk_dcim(&mut afc).await?;
    let entries = if files.is_empty() {
        entries
    } else {
        let requested: HashSet<&str> = files.iter().map(String::as_str).collect();
        let found: HashSet<&str> = entries.iter().map(|entry| entry.path.as_str()).collect();
        for path in &requested {
            anyhow::ensure!(found.contains(path), "phone photo not found: {path}");
        }
        entries
            .into_iter()
            .filter(|entry| requested.contains(entry.path.as_str()))
            .collect()
    };
    println!("{} photo/video file(s) in {}", entries.len(), DCIM_ROOT);
    if list {
        let mut w = std::io::BufWriter::new(std::io::stdout().lock());
        use std::io::Write;
        for e in &entries {
            if writeln!(w, "{:>8} KiB  {}", e.size / 1024, e.path).is_err() {
                break;
            }
        }
        return Ok(());
    }
    let (n, bytes) = pull_photos(&mut afc, &entries, &out, skip_existing, progress).await?;
    println!(
        "pulled {n} file(s), {} MiB total, to {}",
        bytes / 1048576,
        out.display()
    );
    Ok(())
}

/// List user-created phone albums and their photo membership.
async fn list_albums(afc: &mut AfcClient) -> anyhow::Result<()> {
    let work = std::env::temp_dir().join(format!("iphonemagic-albums-{}", std::process::id()));
    std::fs::create_dir_all(&work)?;
    let db = work.join("Photos.sqlite");
    for suffix in ["", "-wal", "-shm"] {
        let remote = format!("{}{}", crate::photopush::PHOTOS_DB, suffix);
        if let Ok(mut fd) = afc.open(&remote, AfcFopenMode::RdOnly).await {
            let data = fd.read_entire().await?;
            fd.close().await?;
            std::fs::write(work.join(format!("Photos.sqlite{suffix}")), &data)?;
        }
    }
    let conn = Connection::open(&db)?;
    print_albums(&conn)?;
    let _ = std::fs::remove_dir_all(work);
    Ok(())
}

enum AlbumMutation {
    Create(String),
    Delete(i64),
    Add(i64, Vec<String>),
    Remove(i64, Vec<String>),
}

async fn mutate_album(
    link: &crate::device::DeviceLink,
    afc: &mut AfcClient,
    mutation: AlbumMutation,
) -> anyhow::Result<()> {
    let mut np = crate::device::notification_proxy(link).await?;
    crate::device::post_sync_started(&mut np).await;
    let work = std::path::PathBuf::from("iphonemagic-photos-work");
    let result = mutate_album_db(afc, &work, mutation).await;
    if result.is_ok() {
        crate::device::post_sync_finished(&mut np).await;
    }
    result
}

async fn restore_database_file(
    link: &crate::device::DeviceLink,
    afc: &mut AfcClient,
    file: &Path,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        file.is_file(),
        "database backup not found: {}",
        file.display()
    );
    anyhow::ensure!(
        std::fs::metadata(file)?.len() > 1_000_000,
        "database backup is unexpectedly small"
    );
    let mut np = crate::device::notification_proxy(link).await?;
    crate::device::post_sync_started(&mut np).await;
    let result = swap_photo_database(afc, file).await;
    if result.is_ok() {
        crate::device::post_sync_finished(&mut np).await;
    }
    result?;
    println!("restored Photos.sqlite from {}", file.display());
    Ok(())
}

async fn mutate_album_db(
    afc: &mut AfcClient,
    work: &Path,
    mutation: AlbumMutation,
) -> anyhow::Result<()> {
    let db = pull_photo_database(afc, work).await?;
    let conn = Connection::open(&db)?;
    conn.execute_batch("PRAGMA foreign_keys=OFF; PRAGMA journal_mode=WAL;")?;
    let message = match mutation {
        AlbumMutation::Create(title) => create_album(&conn, &title)?,
        AlbumMutation::Delete(id) => delete_album(&conn, id)?,
        AlbumMutation::Add(id, files) => change_album_membership(&conn, id, &files, true)?,
        AlbumMutation::Remove(id, files) => change_album_membership(&conn, id, &files, false)?,
    };
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    drop(conn);
    swap_photo_database(afc, &db).await?;
    println!("{message}");
    println!(
        "a pre-change database copy is kept at {}",
        work.join("Photos.sqlite.backup").display()
    );
    Ok(())
}

async fn pull_photo_database(afc: &mut AfcClient, work: &Path) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(work)?;
    let db = work.join("Photos.sqlite");
    for suffix in ["", "-wal", "-shm"] {
        let local = work.join(format!("Photos.sqlite{suffix}"));
        let remote = format!("{}{}", crate::photopush::PHOTOS_DB, suffix);
        match afc.open(&remote, AfcFopenMode::RdOnly).await {
            Ok(mut fd) => {
                let data = fd.read_entire().await?;
                fd.close().await?;
                std::fs::write(local, &data)?;
            }
            Err(_) => {
                let _ = std::fs::remove_file(local);
            }
        }
    }
    anyhow::ensure!(
        db.exists(),
        "could not read {} from the phone",
        crate::photopush::PHOTOS_DB
    );
    std::fs::copy(&db, work.join("Photos.sqlite.backup"))?;
    Ok(db)
}

async fn swap_photo_database(afc: &mut AfcClient, db: &Path) -> anyhow::Result<()> {
    let data = std::fs::read(db)?;
    let tmp = format!("{}.iphonemagic-tmp", crate::photopush::PHOTOS_DB);
    let mut fd = afc.open(&tmp, AfcFopenMode::WrOnly).await?;
    fd.write_entire(&data).await?;
    fd.close().await?;
    afc.rename(&tmp, crate::photopush::PHOTOS_DB).await?;
    let _ = afc
        .remove(format!("{}-wal", crate::photopush::PHOTOS_DB))
        .await;
    let _ = afc
        .remove(format!("{}-shm", crate::photopush::PHOTOS_DB))
        .await;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AlbumMembership {
    table: String,
    album_column: String,
    asset_column: String,
    order_column: String,
}

fn album_membership(conn: &Connection) -> anyhow::Result<AlbumMembership> {
    let mut stmt = conn.prepare(
        "SELECT name FROM sqlite_master
         WHERE type = 'table' AND name LIKE 'Z_%ASSETS'
         ORDER BY name",
    )?;
    let candidates = stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;

    for table in candidates {
        let columns = table_columns(conn, &table)?;
        let Some(album_column) = columns
            .iter()
            .find(|column| column.starts_with("Z_") && column.ends_with("ALBUMS"))
        else {
            continue;
        };
        if !columns.iter().any(|column| column == "Z_3ASSETS") {
            continue;
        }
        let Some(order_column) = columns
            .iter()
            .find(|column| column.starts_with("Z_FOK_") && column.ends_with("ASSETS"))
        else {
            continue;
        };
        return Ok(AlbumMembership {
            table,
            album_column: album_column.clone(),
            asset_column: "Z_3ASSETS".into(),
            order_column: order_column.clone(),
        });
    }

    anyhow::bail!(
        "Photos database has no supported album-membership table (expected a Z_*ASSETS table linking albums to Z_3ASSETS)"
    )
}

fn print_albums(conn: &Connection) -> anyhow::Result<()> {
    let membership = album_membership(conn)?;
    let table = quote_ident(&membership.table);
    let album_column = quote_ident(&membership.album_column);
    let asset_column = quote_ident(&membership.asset_column);
    let mut albums = conn.prepare(&format!(
        "SELECT Z_PK, COALESCE(ZTITLE, ''), COALESCE(ZUUID, ''),
                    (SELECT COUNT(*) FROM {table} r WHERE r.{album_column} = a.Z_PK)
             FROM ZGENERICALBUM a
             WHERE COALESCE(ZKIND, 0) = 2 AND COALESCE(ZTRASHEDSTATE, 0) = 0
               AND ZTITLE IS NOT NULL AND ZTITLE <> ''
             ORDER BY lower(ZTITLE), Z_PK"
    ))?;
    let rows = albums.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
        ))
    })?;
    for row in rows {
        let (id, title, uuid, count) = row?;
        println!("ALBUM\t{id}\t{}\t{uuid}\t{count}", clean_field(&title));
    }
    let mut members = conn.prepare(
        &format!(
            "SELECT r.{album_column}, '/' || TRIM(COALESCE(a.ZDIRECTORY, ''), '/') || '/' || a.ZFILENAME
             FROM {table} r
             JOIN ZGENERICALBUM g ON g.Z_PK = r.{album_column}
             JOIN ZASSET a ON a.Z_PK = r.{asset_column}
             WHERE COALESCE(g.ZKIND, 0) = 2 AND COALESCE(g.ZTRASHEDSTATE, 0) = 0
               AND g.ZTITLE IS NOT NULL AND g.ZTITLE <> ''
             ORDER BY r.{album_column}, a.Z_PK"
        ),
    )?;
    let rows = members.query_map([], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (album, path) = row?;
        println!("MEMBER\t{album}\t{}", clean_field(&path));
    }
    Ok(())
}

fn clean_field(value: &str) -> String {
    value.replace(['\t', '\r', '\n'], " ")
}

fn user_album(conn: &Connection, id: i64) -> anyhow::Result<(String, i64)> {
    conn.query_row(
        "SELECT ZTITLE, Z_ENT FROM ZGENERICALBUM
         WHERE Z_PK = ?1 AND COALESCE(ZKIND, 0) = 2
           AND COALESCE(ZTRASHEDSTATE, 0) = 0 AND ZTITLE IS NOT NULL AND ZTITLE <> ''",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()?
    .ok_or_else(|| anyhow::anyhow!("album {id} is not a user-created album"))
}

fn create_album(conn: &Connection, title: &str) -> anyhow::Result<String> {
    let title = title.trim();
    anyhow::ensure!(!title.is_empty(), "album title cannot be empty");
    anyhow::ensure!(title.len() <= 200, "album title is too long");
    let duplicate: Option<i64> = conn
        .query_row(
            "SELECT Z_PK FROM ZGENERICALBUM WHERE lower(ZTITLE) = lower(?1)
             AND COALESCE(ZKIND, 0) = 2 AND COALESCE(ZTRASHEDSTATE, 0) = 0 LIMIT 1",
            [title],
            |row| row.get(0),
        )
        .optional()?;
    anyhow::ensure!(
        duplicate.is_none(),
        "an album named '{title}' already exists"
    );
    let (template, entity): (i64, i64) = conn.query_row(
        "SELECT Z_PK, Z_ENT FROM ZGENERICALBUM WHERE COALESCE(ZKIND, 0) = 2
         AND COALESCE(ZTRASHEDSTATE, 0) = 0 AND ZTITLE IS NOT NULL AND ZTITLE <> ''
         ORDER BY Z_PK LIMIT 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let id: i64 = conn.query_row(
        "SELECT COALESCE(MAX(Z_PK), 0) + 1 FROM ZGENERICALBUM",
        [],
        |row| row.get(0),
    )?;
    let columns = table_columns(conn, "ZGENERICALBUM")?;
    let copied = columns
        .iter()
        .filter(|column| column.as_str() != "Z_PK")
        .map(|column| quote_ident(column))
        .collect::<Vec<_>>()
        .join(", ");
    conn.execute(
        &format!(
            "INSERT INTO ZGENERICALBUM (Z_PK, {copied})
             SELECT ?1, {copied} FROM ZGENERICALBUM WHERE Z_PK = ?2"
        ),
        params![id, template],
    )?;
    let now = crate::photopush::apple_epoch_now();
    for column in [
        "Z_OPT",
        "ZCACHEDCOUNT",
        "ZCACHEDPHOTOSCOUNT",
        "ZCACHEDVIDEOSCOUNT",
        "ZCLOUDDELETESTATE",
        "ZCLOUDLOCALSTATE",
        "ZISPINNED",
        "ZISPROTOTYPE",
        "ZKIND",
        "ZPENDINGITEMSCOUNT",
        "ZTRASHEDSTATE",
    ] {
        set_album_i64(
            conn,
            &columns,
            column,
            id,
            if column == "ZCLOUDLOCALSTATE" {
                1
            } else if column == "ZKIND" {
                2
            } else {
                0
            },
        )?;
    }
    for column in [
        "ZCREATIONDATE",
        "ZLASTMODIFIEDDATE",
        "ZSTARTDATE",
        "ZCLOUDCREATIONDATE",
    ] {
        set_album_real(conn, &columns, column, id, now)?;
    }
    for column in [
        "ZENDDATE",
        "ZTRASHEDDATE",
        "ZPARENTFOLDER",
        "ZCUSTOMKEYASSET",
    ] {
        set_album_null(conn, &columns, column, id)?;
    }
    set_album_text(conn, &columns, "ZTITLE", id, title)?;
    let uuid = crate::photopush::new_uuid();
    set_album_text(conn, &columns, "ZUUID", id, &uuid)?;
    set_album_text(conn, &columns, "ZCLOUDGUID", id, &uuid)?;
    conn.execute(
        "UPDATE Z_PRIMARYKEY SET Z_MAX = CASE WHEN Z_MAX < ?1 THEN ?1 ELSE Z_MAX END WHERE Z_ENT = ?2",
        params![id, entity],
    )?;
    Ok(format!("created album '{title}' (id {id})"))
}

fn delete_album(conn: &Connection, id: i64) -> anyhow::Result<String> {
    let (title, _) = user_album(conn, id)?;
    let membership = album_membership(conn)?;
    conn.execute(
        &format!(
            "DELETE FROM {} WHERE {} = ?1",
            quote_ident(&membership.table),
            quote_ident(&membership.album_column)
        ),
        [id],
    )?;
    conn.execute("DELETE FROM ZGENERICALBUM WHERE Z_PK = ?1", [id])?;
    Ok(format!("deleted album '{title}'"))
}

fn change_album_membership(
    conn: &Connection,
    id: i64,
    files: &[String],
    add: bool,
) -> anyhow::Result<String> {
    let (title, _) = user_album(conn, id)?;
    let membership = album_membership(conn)?;
    let table = quote_ident(&membership.table);
    let album_column = quote_ident(&membership.album_column);
    let asset_column = quote_ident(&membership.asset_column);
    let order_column = quote_ident(&membership.order_column);
    anyhow::ensure!(!files.is_empty(), "select at least one phone photo");
    let mut asset_ids = Vec::new();
    for file in files {
        let path = if file.starts_with('/') {
            file.clone()
        } else {
            format!("/{file}")
        };
        let asset: Option<i64> = conn
            .query_row(
                "SELECT Z_PK FROM ZASSET
             WHERE '/' || TRIM(COALESCE(ZDIRECTORY, ''), '/') || '/' || ZFILENAME = ?1
             LIMIT 1",
                [&path],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(asset) = asset {
            asset_ids.push(asset);
        }
    }
    anyhow::ensure!(
        !asset_ids.is_empty(),
        "none of the selected phone photos were found in Photos.sqlite"
    );
    let mut changed = 0usize;
    let mut skipped = 0usize;
    for asset in asset_ids {
        let exists: Option<i64> = conn
            .query_row(
                &format!("SELECT 1 FROM {table} WHERE {album_column} = ?1 AND {asset_column} = ?2"),
                params![id, asset],
                |row| row.get(0),
            )
            .optional()?;
        if add {
            if exists.is_some() {
                skipped += 1;
                continue;
            }
            let order_key: i64 = conn.query_row(
                &format!(
                    "SELECT COALESCE(MAX({order_column}), 0) + 1024 FROM {table} WHERE {album_column} = ?1"
                ),
                [id],
                |row| row.get(0),
            )?;
            conn.execute(
                &format!(
                    "INSERT INTO {table} ({album_column}, {asset_column}, {order_column}) VALUES (?1, ?2, ?3)"
                ),
                params![id, asset, order_key],
            )?;
            changed += 1;
        } else if exists.is_some() {
            conn.execute(
                &format!("DELETE FROM {table} WHERE {album_column} = ?1 AND {asset_column} = ?2"),
                params![id, asset],
            )?;
            changed += 1;
        } else {
            skipped += 1;
        }
    }
    update_album_counts(conn, id)?;
    let action = if add { "linked" } else { "removed" };
    Ok(format!(
        "album '{title}': {action} {changed} photo(s), skipped {skipped}"
    ))
}

fn update_album_counts(conn: &Connection, id: i64) -> anyhow::Result<()> {
    let membership = album_membership(conn)?;
    let count: i64 = conn.query_row(
        &format!(
            "SELECT COUNT(*) FROM {} WHERE {} = ?1",
            quote_ident(&membership.table),
            quote_ident(&membership.album_column)
        ),
        [id],
        |row| row.get(0),
    )?;
    let columns = table_columns(conn, "ZGENERICALBUM")?;
    for column in ["ZCACHEDCOUNT", "ZCACHEDPHOTOSCOUNT"] {
        set_album_i64(conn, &columns, column, id, count)?;
    }
    set_album_i64(conn, &columns, "ZCACHEDVIDEOSCOUNT", id, 0)?;
    set_album_i64(conn, &columns, "Z_OPT", id, 1)?;
    set_album_real(
        conn,
        &columns,
        "ZLASTMODIFIEDDATE",
        id,
        crate::photopush::apple_epoch_now(),
    )?;
    Ok(())
}

fn quote_ident(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn set_album_i64(
    conn: &Connection,
    columns: &[String],
    column: &str,
    id: i64,
    value: i64,
) -> anyhow::Result<()> {
    if columns.iter().any(|candidate| candidate == column) {
        conn.execute(
            &format!(
                "UPDATE ZGENERICALBUM SET {} = ?1 WHERE Z_PK = ?2",
                quote_ident(column)
            ),
            params![value, id],
        )?;
    }
    Ok(())
}

fn set_album_real(
    conn: &Connection,
    columns: &[String],
    column: &str,
    id: i64,
    value: f64,
) -> anyhow::Result<()> {
    if columns.iter().any(|candidate| candidate == column) {
        conn.execute(
            &format!(
                "UPDATE ZGENERICALBUM SET {} = ?1 WHERE Z_PK = ?2",
                quote_ident(column)
            ),
            params![value, id],
        )?;
    }
    Ok(())
}

fn set_album_text(
    conn: &Connection,
    columns: &[String],
    column: &str,
    id: i64,
    value: &str,
) -> anyhow::Result<()> {
    if columns.iter().any(|candidate| candidate == column) {
        conn.execute(
            &format!(
                "UPDATE ZGENERICALBUM SET {} = ?1 WHERE Z_PK = ?2",
                quote_ident(column)
            ),
            params![value, id],
        )?;
    }
    Ok(())
}

fn set_album_null(
    conn: &Connection,
    columns: &[String],
    column: &str,
    id: i64,
) -> anyhow::Result<()> {
    if columns.iter().any(|candidate| candidate == column) {
        conn.execute(
            &format!(
                "UPDATE ZGENERICALBUM SET {} = NULL WHERE Z_PK = ?1",
                quote_ident(column)
            ),
            [id],
        )?;
    }
    Ok(())
}

fn table_columns(conn: &Connection, table: &str) -> anyhow::Result<Vec<String>> {
    let escaped = table.replace('"', "\"\"");
    let mut stmt = conn.prepare(&format!("PRAGMA table_info(\"{escaped}\")"))?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(columns)
}

const PHOTO_EXTS: [&str; 8] = ["jpg", "jpeg", "png", "heic", "heif", "mov", "mp4", "gif"];

pub struct PhotoEntry {
    /// Full AFC path, e.g. /DCIM/100APPLE/IMG_0001.HEIC
    pub path: String,
    pub size: u64,
}

fn is_photo(name: &str) -> bool {
    let ext = name
        .rsplit('.')
        .next()
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    PHOTO_EXTS.contains(&ext.as_str())
}

/// Recursively list camera-roll files under /DCIM.
pub async fn walk_dcim(afc: &mut AfcClient) -> anyhow::Result<Vec<PhotoEntry>> {
    let mut out = Vec::new();
    walk(afc, DCIM_ROOT, &mut out, 0).await?;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

async fn walk(
    afc: &mut AfcClient,
    dir: &str,
    out: &mut Vec<PhotoEntry>,
    depth: usize,
) -> anyhow::Result<()> {
    if depth > 5 {
        return Ok(());
    }
    let names = afc.list_dir(dir).await?;
    for name in names {
        if name == "." || name == ".." {
            continue;
        }
        let path = format!("{dir}/{name}");
        let info = match afc.get_file_info(&path).await {
            Ok(i) => i,
            Err(_) => continue,
        };
        if info.st_ifmt.contains("DIR") {
            Box::pin(walk(afc, &path, out, depth + 1)).await?;
        } else if is_photo(&name) {
            out.push(PhotoEntry {
                path,
                size: info.size as u64,
            });
        }
    }
    Ok(())
}

/// Download all entries, preserving the /DCIM subfolder layout under out_dir.
/// Returns (files written, bytes written).
pub async fn pull_photos(
    afc: &mut AfcClient,
    entries: &[PhotoEntry],
    out_dir: &Path,
    skip_existing: bool,
    progress: bool,
) -> anyhow::Result<(usize, u64)> {
    std::fs::create_dir_all(out_dir)?;
    let mut written = 0usize;
    let mut bytes = 0u64;
    let mut processed = 0usize;
    for e in entries {
        let rel = e.path.strip_prefix(DCIM_ROOT).unwrap_or(&e.path);
        let rel = rel.strip_prefix('/').unwrap_or(rel);
        let dest = out_dir.join(rel);
        if skip_existing && dest.exists() {
            processed += 1;
            emit_photo_progress(progress, processed, entries.len(), "skipped", rel);
            continue;
        }
        if !skip_existing && dest.exists() && std::fs::metadata(&dest)?.len() == e.size {
            processed += 1;
            emit_photo_progress(progress, processed, entries.len(), "skipped", rel);
            continue; // already pulled
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut fd = afc.open(&e.path, AfcFopenMode::RdOnly).await?;
        let data = fd.read_entire().await?;
        fd.close().await?;
        std::fs::write(&dest, &data)?;
        written += 1;
        bytes += data.len() as u64;
        processed += 1;
        emit_photo_progress(progress, processed, entries.len(), "copied", rel);
        println!("pulled {} ({} MiB)", rel, data.len() / 1048576);
    }
    Ok((written, bytes))
}

fn emit_photo_progress(progress: bool, done: usize, total: usize, state: &str, file: &str) {
    if !progress {
        return;
    }
    println!("PHOTO_PROGRESS\t{done}\t{total}\t{state}\t{file}");
    use std::io::Write;
    let _ = std::io::stdout().flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn album_membership_detects_current_schema_version() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE Z_34ASSETS (
                Z_34ALBUMS INTEGER,
                Z_3ASSETS INTEGER,
                Z_FOK_3ASSETS INTEGER
             );",
        )
        .unwrap();

        assert_eq!(
            album_membership(&conn).unwrap(),
            AlbumMembership {
                table: "Z_34ASSETS".into(),
                album_column: "Z_34ALBUMS".into(),
                asset_column: "Z_3ASSETS".into(),
                order_column: "Z_FOK_3ASSETS".into(),
            }
        );
    }

    #[test]
    fn album_membership_detects_legacy_schema_version() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE Z_33ASSETS (
                Z_33ALBUMS INTEGER,
                Z_3ASSETS INTEGER,
                Z_FOK_3ASSETS INTEGER
             );",
        )
        .unwrap();

        assert_eq!(album_membership(&conn).unwrap().table, "Z_33ASSETS");
    }
}
