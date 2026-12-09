//! Photos.sqlite schema discovery: the album-membership and
//! album-list join tables, whose entity numbers vary by iOS
//! version (e.g. Z_33ASSETS vs Z_34ASSETS). Discovered from
//! sqlite_master/PRAGMA at runtime instead of hard-coding.

use anyhow::Result;
use rusqlite::Connection;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlbumMembership {
    pub table: String,
    pub album_column: String,
    pub asset_column: String,
    pub order_column: String,
}

pub fn album_membership(conn: &Connection) -> Result<AlbumMembership> {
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


#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlbumListJoin {
    pub table: String,
    pub album_column: String,
    pub list_column: String,
    pub order_column: String,
}

/// The album-list join table (which ordered list an album appears
/// in, e.g. Z_33ALBUMLISTS on current schema). The Photos app only
/// shows albums linked here — a ZGENERICALBUM row without its join
/// row is invisible in the app even though databases read directly
/// would list it.
pub fn albumlist_join(conn: &Connection) -> Result<AlbumListJoin> {
    let mut stmt = conn.prepare(
        "SELECT name FROM sqlite_master
         WHERE type = 'table' AND name LIKE 'Z_%ALBUMLISTS'
         ORDER BY name",
    )?;
    let candidates = stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for table in candidates {
        let columns = table_columns(conn, &table)?;
        let Some(list_column) = columns.iter().find(|c| c.as_str() == "Z_2ALBUMLISTS") else {
            continue;
        };
        let Some(album_column) = columns
            .iter()
            .find(|c| c.starts_with("Z_") && c.ends_with("ALBUMS") && c.as_str() != "Z_2ALBUMLISTS")
        else {
            continue;
        };
        let Some(order_column) = columns
            .iter()
            .find(|c| c.starts_with("Z_FOK_") && c.ends_with("ALBUMS"))
        else {
            continue;
        };
        return Ok(AlbumListJoin {
            table,
            album_column: album_column.clone(),
            list_column: list_column.clone(),
            order_column: order_column.clone(),
        });
    }
    anyhow::bail!("Photos database has no supported album-list join table (Z_*ALBUMLISTS)")
}


pub(crate) fn quote_ident(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

pub fn table_columns(conn: &Connection, table: &str) -> Result<Vec<String>> {
    let escaped = table.replace('"', "\"\"");
    let mut stmt = conn.prepare(&format!("PRAGMA table_info(\"{escaped}\")"))?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(columns)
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

pub(crate) struct KeyAssets {
    pub(crate) table: String,
    pub(crate) album_column: String,
    pub(crate) asset_column: String,
    pub(crate) order_column: String,
}

/// Discover the album key-assets join (Z_33KEYASSETS here): the
/// cover-photo candidates the Photos app shows on album tiles.
/// Real albums carry up to 5; an album without any renders blank.
pub(crate) fn key_assets(conn: &Connection) -> Option<KeyAssets> {
    let mut stmt = conn
        .prepare(
            "SELECT name FROM sqlite_master
             WHERE type = 'table' AND name LIKE 'Z_%KEYASSETS'
             ORDER BY name",
        )
        .ok()?;
    let candidates = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .ok()?
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    for table in candidates {
        let columns = table_columns(conn, &table).ok()?;
        let Some(album_column) = columns
            .iter()
            .find(|c| c.ends_with("ALBUMSBEINGKEYASSETS"))
        else {
            continue;
        };
        let Some(asset_column) = columns.iter().find(|c| {
            c.ends_with("KEYASSETS")
                && c.as_str() != album_column.as_str()
                && !c.starts_with("Z_FOK_")
        }) else {
            continue;
        };
        let Some(order_column) = columns
            .iter()
            .find(|c| c.starts_with("Z_FOK_") && c.ends_with("KEYASSETS"))
        else {
            continue;
        };
        return Some(KeyAssets {
            table,
            album_column: album_column.clone(),
            asset_column: asset_column.clone(),
            order_column: order_column.clone(),
        });
    }
    None
}

