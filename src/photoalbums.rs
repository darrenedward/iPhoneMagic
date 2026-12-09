//! Phone photo-album operations on a pulled Photos.sqlite copy.
//!
//! Albums are Core Data rows in `ZGENERICALBUM` (user albums have
//! `ZKIND = 2`), linked to assets through a schema-versioned join
//! table (`Z_<n>ASSETS` with `Z_3ASSETS` + `Z_FOK_3ASSETS`). The
//! membership table is discovered from the schema at runtime, so
//! this works across iOS versions whose entity numbers differ.
//!
//! Method ported from iPhoneMagic's `photos.rs` album operations,
//! adapted to return structured data instead of printing.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

use crate::photopush;
use crate::photoschema::{
    album_membership, albumlist_join, key_assets, quote_ident, table_columns,
};

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct AlbumInfo {
    pub id: i64,
    pub title: String,
    pub uuid: String,
    pub count: usize,
    /// Member asset paths, e.g. `/DCIM/100APPLE/IMG_0001.JPG`.
    pub members: Vec<String>,
}

/// User-created albums (ZKIND = 2, not trashed, titled) with members.
pub fn list_albums(conn: &Connection) -> Result<Vec<AlbumInfo>> {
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
    let mut out: Vec<AlbumInfo> = albums
        .query_map([], |row| {
            Ok(AlbumInfo {
                id: row.get(0)?,
                title: row.get(1)?,
                uuid: row.get(2)?,
                count: row.get::<_, i64>(3)? as usize,
                members: Vec::new(),
            })
        })?
        .collect::<std::result::Result<_, _>>()?;
    drop(albums);

    let mut members = conn.prepare(&format!(
        "SELECT r.{album_column}, '/' || TRIM(COALESCE(a.ZDIRECTORY, ''), '/') || '/' || a.ZFILENAME
             FROM {table} r
             JOIN ZGENERICALBUM g ON g.Z_PK = r.{album_column}
             JOIN ZASSET a ON a.Z_PK = r.{asset_column}
             WHERE COALESCE(g.ZKIND, 0) = 2 AND COALESCE(g.ZTRASHEDSTATE, 0) = 0
               AND g.ZTITLE IS NOT NULL AND g.ZTITLE <> ''
             ORDER BY r.{album_column}, a.Z_PK"
    ))?;
    let rows = members.query_map([], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (album_id, path) = row?;
        if let Some(album) = out.iter_mut().find(|a| a.id == album_id) {
            album.members.push(path);
        }
    }
    Ok(out)
}

fn user_album(conn: &Connection, id: i64) -> Result<(String, i64)> {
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

pub fn create_album(conn: &Connection, title: &str) -> Result<String> {
    let id = create_album_id(conn, title)?;
    Ok(format!("created album '{title}' (id {id})"))
}

/// Create an album and return its id (message-free core of
/// `create_album`, for flows that then add members in one session).
pub fn create_album_id(conn: &Connection, title: &str) -> Result<i64> {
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
    let now = photopush::apple_epoch_now();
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
    // ZPARENTFOLDER deliberately keeps the template's value (22 = the
    // My Albums folder): the Photos app only lists albums whose
    // parent is that folder, so nulling it hides the new album.
    for column in ["ZENDDATE", "ZTRASHEDDATE", "ZCUSTOMKEYASSET"] {
        set_album_null(conn, &columns, column, id)?;
    }
    set_album_text(conn, &columns, "ZTITLE", id, title)?;
    let uuid = photopush::new_uuid();
    set_album_text(conn, &columns, "ZUUID", id, &uuid)?;
    set_album_text(conn, &columns, "ZCLOUDGUID", id, &uuid)?;
    conn.execute(
        "UPDATE Z_PRIMARYKEY SET Z_MAX = CASE WHEN Z_MAX < ?1 THEN ?1 ELSE Z_MAX END WHERE Z_ENT = ?2",
        params![id, entity],
    )?;
    // Link into the ordered album list (same list as the template,
    // appended at max order + 1024, the device's own step). Without
    // this row the Photos app does not show the album at all.
    let join = albumlist_join(conn)?;
    let list_pk: i64 = conn.query_row(
        &format!(
            "SELECT {} FROM {} WHERE {} = ?1",
            quote_ident(&join.list_column),
            quote_ident(&join.table),
            quote_ident(&join.album_column)
        ),
        [template],
        |row| row.get(0),
    )?;
    let order_key: i64 = conn.query_row(
        &format!(
            "SELECT COALESCE(MAX({}), 0) + 1024 FROM {} WHERE {} = ?1",
            quote_ident(&join.order_column),
            quote_ident(&join.table),
            quote_ident(&join.list_column)
        ),
        [list_pk],
        |row| row.get(0),
    )?;
    conn.execute(
        &format!(
            "INSERT INTO {} ({}, {}, {}) VALUES (?1, ?2, ?3)",
            quote_ident(&join.table),
            quote_ident(&join.album_column),
            quote_ident(&join.list_column),
            quote_ident(&join.order_column)
        ),
        params![id, list_pk, order_key],
    )?;
    Ok(id)
}

pub fn delete_album(conn: &Connection, id: i64) -> Result<String> {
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
    if let Ok(join) = albumlist_join(conn) {
        conn.execute(
            &format!(
                "DELETE FROM {} WHERE {} = ?1",
                quote_ident(&join.table),
                quote_ident(&join.album_column)
            ),
            [id],
        )?;
    }
    conn.execute("DELETE FROM ZGENERICALBUM WHERE Z_PK = ?1", [id])?;
    Ok(format!("deleted album '{title}'"))
}

/// Ensure `asset` is registered as a key (cover) asset of `album`
/// when the album has room (device keeps up to 5). No-op when the
/// schema has no key-assets table.
pub(crate) fn ensure_key_asset(conn: &Connection, album_id: i64, asset: i64) -> Result<()> {
    let Some(ka) = key_assets(conn) else {
        return Ok(());
    };
    let table = quote_ident(&ka.table);
    let ac = quote_ident(&ka.album_column);
    let vc = quote_ident(&ka.asset_column);
    let oc = quote_ident(&ka.order_column);
    let exists: Option<i64> = conn
        .query_row(
            &format!("SELECT 1 FROM {table} WHERE {ac} = ?1 AND {vc} = ?2"),
            params![album_id, asset],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_some() {
        return Ok(());
    }
    let count: i64 = conn.query_row(
        &format!("SELECT COUNT(*) FROM {table} WHERE {ac} = ?1"),
        [album_id],
        |row| row.get(0),
    )?;
    if count >= 5 {
        return Ok(());
    }
    let order_key: i64 = conn.query_row(
        &format!("SELECT COALESCE(MAX({oc}), 1024) + 1024 FROM {table} WHERE {ac} = ?1"),
        [album_id],
        |row| row.get(0),
    )?;
    conn.execute(
        &format!("INSERT INTO {table} ({ac}, {vc}, {oc}) VALUES (?1, ?2, ?3)"),
        params![album_id, asset, order_key],
    )?;
    Ok(())
}

pub(crate) fn drop_key_asset(conn: &Connection, album_id: i64, asset: i64) -> Result<()> {
    let Some(ka) = key_assets(conn) else {
        return Ok(());
    };
    conn.execute(
        &format!(
            "DELETE FROM {} WHERE {} = ?1 AND {} = ?2",
            quote_ident(&ka.table),
            quote_ident(&ka.album_column),
            quote_ident(&ka.asset_column)
        ),
        params![album_id, asset],
    )?;
    Ok(())
}


pub fn change_album_membership(
    conn: &Connection,
    id: i64,
    files: &[String],
    add: bool,
) -> Result<String> {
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
        let exists: Option<i64> = conn.query_row(
            &format!("SELECT 1 FROM {table} WHERE {album_column} = ?1 AND {asset_column} = ?2"),
            params![id, asset],
            |row| row.get(0),
        )
        .optional()?;
        if add {
            // Cover registration runs even for existing members so
            // re-adding repairs albums created without a key asset.
            ensure_key_asset(conn, id, asset)?;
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
            drop_key_asset(conn, id, asset)?;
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

pub(crate) fn update_album_counts(conn: &Connection, id: i64) -> Result<()> {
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
        photopush::apple_epoch_now(),
    )?;
    Ok(())
}

pub 
fn set_album_i64(
    conn: &Connection,
    columns: &[String],
    column: &str,
    id: i64,
    value: i64,
) -> Result<()> {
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
) -> Result<()> {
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
) -> Result<()> {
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
) -> Result<()> {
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
