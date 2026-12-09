//! Camera-roll push (PC -> phone), database layer: JPEG/PNG metadata
//! plus Photos.sqlite row insertion.
//!
//! The insert set mirrors the device's own rows: one ZASSET display
//! row, one ZCLOUDMASTER bookkeeping row, the 1:1
//! ZADDITIONALASSETATTRIBUTES / ZEXTENDEDATTRIBUTES satellites and a
//! Z_PRIMARYKEY counter bump. Every INTEGER state column the device
//! fills at insert time gets an explicit 0 (or the observed
//! insert-time constant): NULL rows are silently dropped by the
//! Photos app's `state == 0` predicates. Analysis-derived columns
//! stay NULL — legitimate for a fresh row; the on-device analysis
//! pipeline fills them in later.
//!
//! Method ported from iPhoneMagic's `photopush.rs` (same verify-by-
//! diffing-real-rows approach), adapted to this crate.

use std::io::Read;

use anyhow::Result;
use rusqlite::{params, Connection};

pub use crate::photometa::PhotoMeta;

pub const PHOTOS_DB: &str = "/PhotoData/Photos.sqlite";
pub const DCIM_APPLE: &str = "/DCIM/100APPLE";

pub struct NewPhoto {
    pub filename: String,
    /// Clip duration in seconds (videos; 0 for stills).
    pub duration: f64,
    pub uuid: String,
    pub uti: &'static str,
    pub meta: PhotoMeta,
    pub file_size: i64,
}

/// Seconds from 2001-01-01 (Apple's Core Data epoch) to now, as f64.
pub fn apple_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
        - 978_307_200.0
}

pub fn apple_epoch_now() -> f64 {
    apple_now()
}

fn rand_small(n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .expect("urandom");
    b
}

pub fn new_uuid() -> String {
    let mut b = rand_small(16);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex::encode(b).to_ascii_uppercase();
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// ZCLOUDMASTERGUID format on-device: 21 random bytes, standard
/// base64, exactly 28 chars (21 % 3 == 0, so no padding).
fn new_master_guid() -> String {
    let b = rand_small(21);
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(28);
    for chunk in b.chunks(3) {
        let n = ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | chunk[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(T[(n >> 6) as usize & 63] as char);
        out.push(T[n as usize & 63] as char);
    }
    out
}

fn next_pk(conn: &Connection, entity: &str, table: &str) -> Result<i64> {
    let zmax: i64 = conn
        .query_row(
            "SELECT Z_MAX FROM Z_PRIMARYKEY WHERE Z_NAME = ?1",
            [entity],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let max_row: i64 = conn.query_row(
        &format!("SELECT COALESCE(MAX(Z_PK), 0) FROM {table}"),
        [],
        |r| r.get(0),
    )?;
    Ok(zmax.max(max_row) + 1)
}

fn bump_pk(conn: &Connection, entity: &str, pk: i64) -> Result<()> {
    conn.execute(
        "UPDATE Z_PRIMARYKEY SET Z_MAX = ?2 WHERE Z_NAME = ?1 AND Z_MAX < ?2",
        [entity.to_string(), pk.to_string()],
    )?;
    Ok(())
}

/// The device's Core Data change-journal triggers call these
/// app-defined SQL functions; only the real Core Data runtime
/// registers them. We register no-op stubs so our inserts run
/// through the triggers instead of failing with "no such function".
const JOURNAL_FNS: [&str; 3] = [
    "NSCoreDataDATriggerInsertUpdatedAffectedObjectValue",
    "NSCoreDataDATriggerUpdatedAffectedObjectValue",
    "NSCoreDataTriggerUpdateAffectedObjectValue",
];

/// ZASSET state columns the device fills at insert time, with the
/// constant every real row carries (diffed against both camera and
/// app-imported rows: NULL here is what made the first push
/// invisible — SQLite `col == 0` predicates drop NULL rows).
/// Analysis-derived columns are NOT listed; they are legitimately
/// NULL on a fresh row and filled by the daemon later.
const ASSET_STATES: &[(&str, &str)] = &[
    ("ZACTIVELIBRARYSCOPEPARTICIPATIONSTATE", "0"),
    ("ZADJUSTMENTSSTATE", "0"),
    ("ZALBUMASSOCIATIVITY", "0"),
    ("ZAVALANCHEKIND", "0"),
    ("ZAVALANCHEPICKTYPE", "0"),
    ("ZBUNDLESCOPE", "0"),
    ("ZCAMERAPROCESSINGADJUSTMENTSTATE", "0"),
    ("ZCLOUDDELETESTATE", "0"),
    ("ZCLOUDDOWNLOADREQUESTS", "0"),
    ("ZCLOUDLOCALSTATE", "1"),
    ("ZCOMPACTSCSENSITIVITYANALYSIS", "0"),
    ("ZCURRENTSLEETCAST", "0"),
    ("ZDEFERREDPROCESSINGNEEDED", "0"),
    ("ZDEPTHTYPE", "0"),
    ("ZDERIVEDCAMERACAPTUREDEVICE", "0"),
    ("ZDUPLICATEASSETVISIBILITYSTATE", "0"),
    ("ZFACEAREAPOINTS", "0"),
    ("ZFAVORITE", "0"),
    ("ZGENERATIVEMEMORYCREATIONELIGIBILITYSTATE", "0"),
    ("ZHDRTYPE", "0"),
    ("ZHIDDEN", "0"),
    ("ZHIGHFRAMERATESTATE", "0"),
    ("ZISDETECTEDSCREENSHOT", "0"),
    ("ZISMAGICCARPET", "0"),
    ("ZISRECENTLYSAVED", "0"),
    ("ZKINDSUBTYPE", "0"),
    ("ZLIBRARYSCOPESHARESTATE", "0"),
    ("ZPLAYBACKVARIATION", "0"),
    ("ZPROXYSTATE", "0"),
    ("ZSEARCHINDEXREBUILDSTATE", "0"),
    ("ZSPATIALTYPE", "0"),
    ("ZSYNDICATIONSTATE", "0"),
    ("ZTRASHEDREASON", "0"),
    ("ZTRASHEDSTATE", "0"),
    ("ZVIDEOCPDURATIONVALUE", "0"),
    ("ZVIDEOCPVISIBILITYSTATE", "0"),
    ("ZVIDEODEFERREDPROCESSINGNEEDED", "0"),
    ("ZVIDEOKEYFRAMETIMESCALE", "0"),
    ("ZVIDEOKEYFRAMEVALUE", "0"),
    ("ZVISIBILITYSTATE", "0"),
    // 0 on every real camera asset; NULL on ours made rows look
    // unfinished to the Photos app's predicates.
    ("ZRECENCYTYPE", "0"),
    ("ZPOWDERSTATE", "0"),
    ("ZRATING", "0"),
];

/// The subset of ASSET_STATES this device's ZASSET actually has
/// (schema varies by iOS version; e.g. ZISRECENTLYSAVED is absent
/// on iOS 27). Inserting a nonexistent column fails the whole push.
fn existing_states(conn: &Connection) -> Result<Vec<(&'static str, &'static str)>> {
    let have: std::collections::HashSet<String> =
        crate::photoschema::table_columns(conn, "ZASSET")?
            .into_iter()
            .collect();
    Ok(ASSET_STATES
        .iter()
        .copied()
        .filter(|(c, _)| have.contains(*c))
        .collect())
}

fn state_cols(states: &[(&str, &str)]) -> String {
    states.iter().map(|(c, _)| *c).collect::<Vec<_>>().join(", ")
}

fn state_vals(states: &[(&str, &str)]) -> String {
    states.iter().map(|(_, v)| *v).collect::<Vec<_>>().join(", ")
}

fn state_sets(states: &[(&str, &str)]) -> String {
    states
        .iter()
        .map(|(c, v)| format!("{c} = {v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Bookkeeping values every real ZCLOUDMASTER carries.
const MASTER_STATES: &str = "ZCLOUDLOCALSTATE = 3, ZFULLSIZEJPEGSOURCE = 1, ZIMPORTEDBY = 3, \
    ZPLACEHOLDERSTATE = 0, ZVIDEOFRAMERATE = 0, ZPROXYSTATE = 0";

const IMPORTER_BUNDLE: &str = "rs.iphonemagic";
const IMPORTER_NAME: &str = "iPhoneMagic";

/// Rows pushed by an earlier version left the state columns NULL
/// (invisible to the Photos app). Bring them up to the
/// fresh-insert shape.
fn normalize_prior_pushes(conn: &Connection) -> Result<usize> {
    let states = existing_states(conn)?;
    let stale: Vec<(i64, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT Z_PK, ZMASTER FROM ZASSET \
             WHERE ZDIRECTORY = 'DCIM/100APPLE' AND ZTRASHEDSTATE IS NULL",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<std::result::Result<_, _>>()?
    };
    for (pk, master) in &stale {
        conn.execute(
            &format!(
                "UPDATE ZASSET SET {}, ZDURATION = 0.0, \
                 ZORIGINALCOLORSPACE = 'sRGB IEC61966-2.1', ZCLOUDASSETGUID = ?2, \
                 ZTHUMBNAILINDEX = (SELECT COALESCE(MAX(ZTHUMBNAILINDEX), -1) + 1 FROM ZASSET) \
                 WHERE Z_PK = ?1",
                state_sets(&states)
            ),
            params![pk, new_uuid()],
        )?;
        conn.execute(
            &format!(
                "UPDATE ZCLOUDMASTER SET {}, ZCLOUDMASTERGUID = ?2, \
                 ZIMPORTEDBYBUNDLEIDENTIFIER = '{IMPORTER_BUNDLE}', \
                 ZIMPORTEDBYDISPLAYNAME = '{IMPORTER_NAME}', \
                 ZMEDIAMETADATATYPE = 'CGImageProperties' \
                 WHERE Z_PK = ?1 AND ZCLOUDMASTERGUID IS NULL",
                MASTER_STATES
            ),
            params![master, new_master_guid()],
        )?;
    }
    Ok(stale.len())
}

/// Register no-op stubs for the Core Data change-journal trigger
/// functions (any ZASSET/ZCLOUDMASTER write fires them).
fn register_journal_stubs(conn: &Connection) {
    use rusqlite::functions::FunctionFlags;
    for f in JOURNAL_FNS {
        let _ = conn.create_scalar_function(f, -1, FunctionFlags::default(), |_| {
            Ok::<i64, rusqlite::Error>(0)
        });
    }
}

/// Fill NULL insert-time state columns (from the schema-filtered
/// list) on DCIM/100APPLE assets pushed by older builds. Returns
/// values touched. Real camera rows are untouched (non-NULL
/// values are kept via the IS NULL guard).
pub fn repair_states(conn: &Connection) -> Result<usize> {
    register_journal_stubs(conn);
    let states = existing_states(conn)?;
    let mut touched = 0usize;
    for (col, val) in &states {
        let n = conn.execute(
            &format!(
                "UPDATE ZASSET SET {col} = {val} \
                 WHERE ZDIRECTORY = 'DCIM/100APPLE' AND {col} IS NULL"
            ),
            [],
        )?;
        touched += n;
    }
    Ok(touched)
}

/// Insert one row-set per photo; returns the new ZASSET primary keys.
pub fn insert_photos(conn: &Connection, photos: &[NewPhoto]) -> Result<Vec<i64>> {
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=OFF;")?;
    register_journal_stubs(conn);
    let states = existing_states(conn)?;
    let repaired = normalize_prior_pushes(conn)?;
    if repaired > 0 {
        eprintln!("normalized {repaired} row(s) pushed by an older version");
    }
    let mut thumb: i64 = conn.query_row(
        "SELECT COALESCE(MAX(ZTHUMBNAILINDEX), -1) + 1 FROM ZASSET",
        [],
        |r| r.get(0),
    )?;
    let now = apple_now();
    let mut pks = Vec::new();
    for p in photos {
        let asset_pk = next_pk(conn, "Asset", "ZASSET")?;
        let attr_pk = next_pk(
            conn,
            "AdditionalAssetAttributes",
            "ZADDITIONALASSETATTRIBUTES",
        )?;
        let ext_pk = next_pk(conn, "ExtendedAttributes", "ZEXTENDEDATTRIBUTES")?;
        let master_pk = next_pk(conn, "CloudMaster", "ZCLOUDMASTER")?;
        let m = &p.meta;
        let (dw, dh) = if (5..=8).contains(&m.orientation) {
            (m.height, m.width)
        } else {
            (m.width, m.height)
        };
        let (kind, playback, colorspace): (i64, i64, Option<String>) = match p.uti {
            "com.apple.quicktime-movie" | "public.mpeg-4" => (1, 4, None),
            _ => (0, 1, Some("sRGB IEC61966-2.1".to_string())),
        };
        conn.execute(
            &format!(
                "INSERT INTO ZCLOUDMASTER (Z_PK, Z_ENT, Z_OPT, {}, ZCREATIONDATE, ZIMPORTDATE,
                    ZCLOUDMASTERGUID, ZIMPORTEDBYBUNDLEIDENTIFIER, ZIMPORTEDBYDISPLAYNAME,
                    ZMEDIAMETADATATYPE, ZORIGINALFILENAME, ZORIGINALORIENTATION,
                    ZUNIFORMTYPEIDENTIFIER)
                 VALUES (?1, 15, 1, 3, 1, 3, 0, 0, 0, ?2, ?3, ?4, ?5, ?6, 'CGImageProperties', ?7, ?8, ?9)",
                "ZCLOUDLOCALSTATE, ZFULLSIZEJPEGSOURCE, ZIMPORTEDBY, ZPLACEHOLDERSTATE, ZVIDEOFRAMERATE, ZPROXYSTATE"
            ),
            params![
                master_pk, m.created, now, new_master_guid(),
                IMPORTER_BUNDLE, IMPORTER_NAME, p.filename, m.orientation, p.uti
            ],
        )?;
        conn.execute(
            &format!(
                "INSERT INTO ZASSET (Z_PK, Z_ENT, Z_OPT, ZCOMPLETE, ZKIND, ZPLAYBACKSTYLE,
                    ZSAVEDASSETTYPE, ZHEIGHT, ZWIDTH, ZORIENTATION, ZDURATION,
                    ZADDEDDATE, ZDATECREATED, ZMODIFICATIONDATE, ZSORTTOKEN,
                    ZDIRECTORY, ZFILENAME, ZUNIFORMTYPEIDENTIFIER, ZUUID,
                    ZCLOUDASSETGUID, ZORIGINALCOLORSPACE, ZTHUMBNAILINDEX,
                    ZMASTER, ZADDITIONALATTRIBUTES, ZEXTENDEDATTRIBUTES, {})
                 VALUES (?1, 3, 1, 1, ?16, ?17, 3, ?2, ?3, ?4, ?18, ?5, ?6, ?5, ?6,
                    ?7, ?8, ?9, ?10, ?11, ?19, ?12, ?13, ?14, ?15, {})",
                state_cols(&states),
                state_vals(&states)
            ),
            params![
                asset_pk,
                dh,
                dw,
                m.orientation,
                now,
                m.created,
                "DCIM/100APPLE",
                p.filename,
                p.uti,
                p.uuid,
                new_uuid(),
                thumb,
                master_pk,
                attr_pk,
                ext_pk,
                kind,
                playback,
                p.duration,
                colorspace,
            ],
        )?;
        // Per-kind constants diffed from real device rows (best
        // effort: ignore if a schema lacks the column).
        if p.uti == "public.heic" || p.uti == "public.heif" {
            let _ = conn.execute(
                "UPDATE ZASSET SET ZHDRTYPE = 10 WHERE Z_PK = ?1",
                params![asset_pk],
            );
        }
        if kind == 1 {
            let _ = conn.execute(
                "UPDATE ZASSET SET ZVIDEOKEYFRAMETIMESCALE = 600, ZVIDEOKEYFRAMEVALUE = 0
                 WHERE Z_PK = ?1",
                params![asset_pk],
            );
        }
        conn.execute(
            "INSERT INTO ZADDITIONALASSETATTRIBUTES (Z_PK, Z_ENT, Z_OPT, ZALLOWEDFORANALYSIS,
                ZDATECREATEDSOURCE, ZORIGINALFILESIZE, ZORIGINALHEIGHT, ZORIGINALWIDTH,
                ZORIGINALORIENTATION, ZEXIFTIMESTAMPSTRING, ZORIGINALFILENAME, ZASSET)
             VALUES (?1, 1, 1, 1, 3, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                attr_pk,
                p.file_size,
                m.height,
                m.width,
                m.orientation,
                m.exif_ts,
                p.filename,
                asset_pk
            ],
        )?;
        conn.execute(
            "INSERT INTO ZEXTENDEDATTRIBUTES (Z_PK, Z_ENT, Z_OPT, ZORIENTATION, ZDATECREATED, ZASSET)
             VALUES (?1, 28, 1, ?2, ?3, ?4)",
            params![ext_pk, m.orientation, m.created, asset_pk],
        )?;
        for (entity, pk) in [
            ("Asset", asset_pk),
            ("AdditionalAssetAttributes", attr_pk),
            ("ExtendedAttributes", ext_pk),
            ("CloudMaster", master_pk),
        ] {
            bump_pk(conn, entity, pk)?;
        }
        pks.push(asset_pk);
        thumb += 1;
    }
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    Ok(pks)
}

