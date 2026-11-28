//! Camera-roll push (PC -> phone): JPEG/PNG files into /DCIM/100APPLE plus
//! Photos.sqlite surgery.
//!
//! The insert set mirrors the device's own rows: one ZASSET display row, one
//! ZCLOUDMASTER bookkeeping row, the 1:1 ZADDITIONALASSETATTRIBUTES /
//! ZEXTENDEDATTRIBUTES satellites and a Z_PRIMARYKEY counter bump. Every
//! INTEGER state column the device fills at insert time gets an explicit 0
//! (or the observed insert-time constant): NULL rows are silently dropped by
//! the Photos app's `state == 0` predicates. Analysis-derived columns (scores,
//! moments, packed crop rects) stay NULL — that is legitimate for a fresh row
//! and the on-device analysis pipeline fills them in later.

use anyhow::Result;
use idevice::services::afc::opcode::AfcFopenMode;
use idevice::services::afc::AfcClient;
use rusqlite::Connection;
use std::path::{Path, PathBuf};

pub const PHOTOS_DB: &str = "/PhotoData/Photos.sqlite";
pub const DCIM_APPLE: &str = "/DCIM/100APPLE";

const PUSH_EXTS: [&str; 3] = ["jpg", "jpeg", "png"];

pub struct PhotoMeta {
    pub width: i64,
    pub height: i64,
    pub orientation: i64,
    pub created: f64,
    pub exif_ts: Option<String>,
}

fn apple_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
        - 978307200.0
}

pub fn apple_epoch_now() -> f64 {
    apple_now()
}

fn apple_from_mtime(p: &Path) -> f64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64() - 978307200.0)
        .unwrap_or_else(apple_now)
}

/// "2024:05:01 10:20:30" -> Apple epoch seconds (treated as UTC; EXIF carries
/// no zone, so order within one camera stays correct).
fn exif_to_apple(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    if b.len() != 19
        || b[4] != b':'
        || b[7] != b':'
        || b[13] != b':'
        || b[16] != b':'
        || b[10] != b' '
    {
        return None;
    }
    let num = |a: usize, z: usize| s.get(a..z).and_then(|x| x.parse::<i64>().ok());
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (h, mi, sec) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    // days from civil (Hinnant) -> unix days
    let y = if mo <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some((days * 86400 + h * 3600 + mi * 60 + sec) as f64 - 978307200.0)
}

/// Minimal TIFF/EXIF walk: orientation (IFD0 tag 0x0112) and
/// DateTimeOriginal (Exif sub-IFD tag 0x9003).
fn parse_tiff(t: &[u8], orientation: &mut i64, ts: &mut Option<String>) {
    if t.len() < 8 {
        return;
    }
    let le = t[0] == b'I' && t[1] == b'I';
    let rd16 = |b: &[u8]| -> u16 {
        if le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        }
    };
    let rd32 = |b: &[u8]| -> u32 {
        if le {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        }
    };
    let mut exif_off = 0usize;
    let ifd0 = rd32(&t[4..8]) as usize;
    if ifd0 + 2 <= t.len() {
        for k in 0..rd16(&t[ifd0..ifd0 + 2]) as usize {
            let e = ifd0 + 2 + k * 12;
            if e + 12 > t.len() {
                break;
            }
            let tag = rd16(&t[e..e + 2]);
            let count = rd32(&t[e + 4..e + 8]);
            match tag {
                0x0112 if count == 1 => *orientation = rd16(&t[e + 8..e + 10]) as i64,
                0x8769 => exif_off = rd32(&t[e + 8..e + 12]) as usize,
                _ => {}
            }
        }
    }
    if exif_off + 2 <= t.len() && exif_off != 0 {
        for k in 0..rd16(&t[exif_off..exif_off + 2]) as usize {
            let e = exif_off + 2 + k * 12;
            if e + 12 > t.len() {
                break;
            }
            let tag = rd16(&t[e..e + 2]);
            let count = rd32(&t[e + 4..e + 8]);
            if tag == 0x9003 && count >= 19 && count <= 20 {
                let off = rd32(&t[e + 8..e + 12]) as usize;
                if off + 19 <= t.len() {
                    let s = String::from_utf8_lossy(&t[off..off + 19]).to_string();
                    if exif_to_apple(&s).is_some() {
                        *ts = Some(s);
                    }
                }
            }
        }
    }
}

/// JPEG dimensions + EXIF orientation/time from the marker stream.
pub fn jpeg_meta(data: &[u8], mtime: f64) -> Option<PhotoMeta> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    const SOF: [u8; 12] = [
        0xC0, 0xC1, 0xC2, 0xC3, 0xC5, 0xC6, 0xC7, 0xC9, 0xCA, 0xCB, 0xCD, 0xCE,
    ];
    let mut i = 2;
    let (mut w, mut h) = (0i64, 0i64);
    let mut orientation = 1i64;
    let mut exif_ts: Option<String> = None;
    while i + 4 <= data.len() {
        if data[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = data[i + 1];
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            i += 2;
            continue;
        }
        let len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
        if len < 2 || i + 2 + len > data.len() {
            return None;
        }
        let seg = &data[i + 4..i + 2 + len];
        if SOF.contains(&marker) && seg.len() >= 5 {
            h = u16::from_be_bytes([seg[1], seg[2]]) as i64;
            w = u16::from_be_bytes([seg[3], seg[4]]) as i64;
        } else if marker == 0xE1 && seg.starts_with(b"Exif\0\0") && seg.len() > 14 {
            parse_tiff(&seg[6..], &mut orientation, &mut exif_ts);
        }
        i += 2 + len;
    }
    if w == 0 || h == 0 {
        return None;
    }
    let created = exif_ts.as_deref().and_then(exif_to_apple).unwrap_or(mtime);
    Some(PhotoMeta {
        width: w,
        height: h,
        orientation,
        created,
        exif_ts,
    })
}

pub fn png_meta(data: &[u8], mtime: f64) -> Option<PhotoMeta> {
    if data.len() < 24 || &data[..8] != b"\x89PNG\r\n\x1a\n" || &data[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([data[16], data[17], data[18], data[19]]) as i64;
    let h = u32::from_be_bytes([data[20], data[21], data[22], data[23]]) as i64;
    if w == 0 || h == 0 {
        return None;
    }
    Some(PhotoMeta {
        width: w,
        height: h,
        orientation: 1,
        created: mtime,
        exif_ts: None,
    })
}

fn rand16() -> [u8; 16] {
    use std::io::Read;
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .expect("urandom");
    b
}

pub fn new_uuid() -> String {
    let mut b = rand16();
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

/// ZCLOUDMASTERGUID format on-device: 21 random bytes, standard base64,
/// exactly 28 chars (21 % 3 == 0, so no padding).
fn new_master_guid() -> String {
    use std::io::Read;
    let mut b = [0u8; 21];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .expect("urandom");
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

pub struct NewPhoto {
    pub filename: String,
    pub uuid: String,
    pub uti: &'static str,
    pub meta: PhotoMeta,
    pub file_size: i64,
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

/// The device's Core Data change-journal triggers call these app-defined SQL
/// functions; only the real Core Data runtime registers them. We register
/// no-op stubs so our inserts run through the triggers (which also maintain
/// the denormalized columns) instead of failing with "no such function".
const JOURNAL_FNS: [&str; 3] = [
    "NSCoreDataDATriggerInsertUpdatedAffectedObjectValue",
    "NSCoreDataDATriggerUpdatedAffectedObjectValue",
    "NSCoreDataTriggerUpdateAffectedObjectValue",
];

/// ZASSET state columns the device fills at insert time, with the constant
/// every real row carries (diffed against both camera and app-imported rows:
/// NULL here is what made the first push invisible — SQLite `col == 0`
/// predicates drop NULL rows). Analysis-derived columns are NOT listed; they
/// are legitimately NULL on a fresh row and filled by the daemon later.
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
];

fn state_cols() -> String {
    ASSET_STATES
        .iter()
        .map(|(c, _)| *c)
        .collect::<Vec<_>>()
        .join(", ")
}

fn state_vals() -> String {
    ASSET_STATES
        .iter()
        .map(|(_, v)| *v)
        .collect::<Vec<_>>()
        .join(", ")
}

fn state_sets() -> String {
    ASSET_STATES
        .iter()
        .map(|(c, v)| format!("{c} = {v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Bookkeeping values every real ZCLOUDMASTER carries (camera and imported
/// rows alike). ZCLOUDMASTERGUID is client-generated (21 random bytes,
/// base64) — every master on the device has one.
const MASTER_STATES: &str = "ZCLOUDLOCALSTATE = 3, ZFULLSIZEJPEGSOURCE = 1, ZIMPORTEDBY = 3, \
    ZPLACEHOLDERSTATE = 0, ZVIDEOFRAMERATE = 0, ZPROXYSTATE = 0";

const IMPORTER_BUNDLE: &str = "im.phonemagic";
const IMPORTER_NAME: &str = "iPhoneMagic";

/// Rows pushed by an earlier version left the state columns NULL (invisible
/// to the Photos app). Bring them up to the fresh-insert shape.
fn normalize_prior_pushes(conn: &Connection) -> Result<usize> {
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
                state_sets()
            ),
            rusqlite::params![pk, new_uuid()],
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
            rusqlite::params![master, new_master_guid()],
        )?;
    }
    Ok(stale.len())
}

/// Insert one row-set per photo; returns the new ZASSET primary keys.
pub fn insert_photos(conn: &Connection, photos: &[NewPhoto]) -> Result<Vec<i64>> {
    use rusqlite::functions::FunctionFlags;
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=OFF;")?;
    for f in JOURNAL_FNS {
        let _ = conn.create_scalar_function(f, -1, FunctionFlags::default(), |_| {
            Ok::<i64, rusqlite::Error>(0)
        });
    }
    let repaired = normalize_prior_pushes(conn)?;
    if repaired > 0 {
        println!("normalized {repaired} row(s) pushed by an older version");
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
        conn.execute(
            &format!(
                "INSERT INTO ZCLOUDMASTER (Z_PK, Z_ENT, Z_OPT, {}, ZCREATIONDATE, ZIMPORTDATE,
                    ZCLOUDMASTERGUID, ZIMPORTEDBYBUNDLEIDENTIFIER, ZIMPORTEDBYDISPLAYNAME,
                    ZMEDIAMETADATATYPE, ZORIGINALFILENAME, ZORIGINALORIENTATION,
                    ZUNIFORMTYPEIDENTIFIER)
                 VALUES (?1, 15, 1, 3, 1, 3, 0, 0, 0, ?2, ?3, ?4, ?5, ?6, 'CGImageProperties', ?7, ?8, ?9)",
                "ZCLOUDLOCALSTATE, ZFULLSIZEJPEGSOURCE, ZIMPORTEDBY, ZPLACEHOLDERSTATE, ZVIDEOFRAMERATE, ZPROXYSTATE"
            ),
            rusqlite::params![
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
                 VALUES (?1, 3, 1, 1, 0, 1, 3, ?2, ?3, ?4, 0.0, ?5, ?6, ?5, ?6,
                    ?7, ?8, ?9, ?10, ?11, 'sRGB IEC61966-2.1', ?12, ?13, ?14, ?15, {})",
                state_cols(),
                state_vals()
            ),
            rusqlite::params![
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
                ext_pk
            ],
        )?;
        conn.execute(
            "INSERT INTO ZADDITIONALASSETATTRIBUTES (Z_PK, Z_ENT, Z_OPT, ZALLOWEDFORANALYSIS,
                ZDATECREATEDSOURCE, ZORIGINALFILESIZE, ZORIGINALHEIGHT, ZORIGINALWIDTH,
                ZORIGINALORIENTATION, ZEXIFTIMESTAMPSTRING, ZORIGINALFILENAME, ZASSET)
             VALUES (?1, 1, 1, 1, 3, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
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
            rusqlite::params![ext_pk, m.orientation, m.created, asset_pk],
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

fn collect(dir: &Path, out: &mut Vec<(PathBuf, PhotoMeta)>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)?;
        if meta.is_dir() {
            collect(&path, out)?;
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if !PUSH_EXTS.contains(&ext.as_str()) {
            continue;
        }
        let data = std::fs::read(&path)?;
        let mtime = apple_from_mtime(&path);
        let parsed = match ext.as_str() {
            "png" => png_meta(&data, mtime),
            _ => jpeg_meta(&data, mtime),
        };
        match parsed {
            Some(m) => out.push((path, m)),
            None => eprintln!("skip (unparsable): {}", path.display()),
        }
    }
    Ok(())
}

/// Push every JPEG/PNG under `dir` into the camera roll. `work` receives a
/// pristine copy of the pre-surgery database (Photos.sqlite.backup) so a bad
/// run can be rolled back by pushing that file back.
pub async fn push_dir(
    afc: &mut AfcClient,
    dir: &Path,
    work: &Path,
    selected: Option<&[PathBuf]>,
    progress: bool,
) -> Result<usize> {
    anyhow::ensure!(dir.is_dir(), "{} is not a directory", dir.display());
    let mut files = Vec::new();
    collect(dir, &mut files)?;
    if let Some(selected) = selected {
        let selected = selected
            .iter()
            .filter_map(|path| std::fs::canonicalize(path).ok())
            .collect::<std::collections::HashSet<_>>();
        files.retain(|(path, _)| {
            std::fs::canonicalize(path)
                .map(|path| selected.contains(&path))
                .unwrap_or(false)
        });
    }
    anyhow::ensure!(
        !files.is_empty(),
        "no parsable jpg/png files under {}",
        dir.display()
    );
    files.sort_by(|a, b| a.1.created.partial_cmp(&b.1.created).unwrap());

    // continue the camera's IMG_NNNN numbering
    let names = afc.list_dir(DCIM_APPLE).await?;
    let next = names
        .iter()
        .filter_map(|n| n.strip_prefix("IMG_").and_then(|r| r.split('.').next()))
        .filter_map(|d| d.parse::<u32>().ok())
        .max()
        .unwrap_or(0)
        + 1;

    // pull happens only after the upload so the pull->swap window (during
    // which the photo daemon's own WAL writes would be discarded by the
    // atomic swap) stays as short as possible
    let photos: Vec<NewPhoto> = files
        .iter()
        .enumerate()
        .map(|(i, (path, meta))| {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();
            let ext = if ext == "jpeg" { "jpg" } else { ext.as_str() };
            let uti = if ext == "png" {
                "public.png"
            } else {
                "public.jpeg"
            };
            NewPhoto {
                filename: format!("IMG_{:04}.{}", next + i as u32, ext.to_uppercase()),
                uuid: new_uuid(),
                uti,
                meta: PhotoMeta {
                    width: meta.width,
                    height: meta.height,
                    orientation: meta.orientation,
                    created: meta.created,
                    exif_ts: meta.exif_ts.clone(),
                },
                file_size: std::fs::metadata(path).map(|m| m.len() as i64).unwrap_or(0),
            }
        })
        .collect();

    // upload files first: stray files without rows are invisible, rows
    // without files would show as broken thumbnails
    for (i, (path, _)) in files.iter().enumerate() {
        let remote = format!("{DCIM_APPLE}/{}", photos[i].filename);
        let data = std::fs::read(path)?;
        let mut fd = afc.open(&remote, AfcFopenMode::WrOnly).await?;
        fd.write_entire(&data).await?;
        fd.close().await?;
        if progress {
            println!(
                "PHOTO_PROGRESS\t{}\t{}\tcopied\t{}",
                i + 1,
                files.len(),
                path.display()
            );
            use std::io::Write;
            let _ = std::io::stdout().flush();
        }
        println!("pushed {} -> {}", path.display(), remote);
    }

    // fresh pull of the live database (wal applied on open)
    std::fs::create_dir_all(work)?;
    let db_local = work.join("Photos.sqlite");
    for suffix in ["", "-wal", "-shm"] {
        let remote = format!("{PHOTOS_DB}{suffix}");
        if let Ok(mut fd) = afc.open(&remote, AfcFopenMode::RdOnly).await {
            let data = fd.read_entire().await?;
            fd.close().await?;
            std::fs::write(work.join(format!("Photos.sqlite{suffix}")), &data)?;
        }
    }
    anyhow::ensure!(
        db_local.exists(),
        "could not read {PHOTOS_DB} from the phone"
    );
    std::fs::copy(&db_local, work.join("Photos.sqlite.backup"))?;

    let conn = Connection::open(&db_local)?;
    insert_photos(&conn, &photos)?;
    drop(conn);

    // atomic swap immediately after the surgery
    let data = std::fs::read(&db_local)?;
    let tmp = format!("{PHOTOS_DB}.iphonemagic-tmp");
    let mut fd = afc.open(&tmp, AfcFopenMode::WrOnly).await?;
    fd.write_entire(&data).await?;
    fd.close().await?;
    afc.rename(&tmp, PHOTOS_DB).await?;
    let _ = afc.remove(format!("{PHOTOS_DB}-wal")).await;
    let _ = afc.remove(format!("{PHOTOS_DB}-shm")).await;
    Ok(files.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exif_time_parse() {
        let t = exif_to_apple("2024:05:01 10:20:30").unwrap();
        assert!((t - (1714558830.0 - 978307200.0)).abs() < 1.0, "{t}");
        assert!(exif_to_apple("not a date").is_none());
        assert!(exif_to_apple("2024:13:01 10:20:30").is_none());
    }

    #[test]
    fn png_dims() {
        let mut buf = b"\x89PNG\r\n\x1a\n".to_vec();
        buf.extend_from_slice(&0u32.to_be_bytes()); // IHDR len
        buf.extend_from_slice(b"IHDR");
        buf.extend_from_slice(&1920u32.to_be_bytes());
        buf.extend_from_slice(&1080u32.to_be_bytes());
        let m = png_meta(&buf, 100.0).unwrap();
        assert_eq!(
            (m.width, m.height, m.orientation, m.created),
            (1920, 1080, 1, 100.0)
        );
        assert!(png_meta(b"nope", 0.0).is_none());
    }

    #[test]
    fn jpeg_dims_and_exif() {
        // TIFF layout: hdr(8) + IFD0[count(2)+2 entries(24)+next(4)] + sub-IFD[count(2)+entry(12)] + value(20)
        let sub_off = 8 + 2 + 24 + 4; // 38
        let val_off = sub_off + 2 + 12; // 52
        let mut tiff: Vec<u8> = Vec::new();
        tiff.extend_from_slice(b"II*\0");
        tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset
        tiff.extend_from_slice(&2u16.to_le_bytes()); // 2 IFD0 entries
        tiff.extend_from_slice(&0x0112u16.to_le_bytes()); // orientation tag
        tiff.extend_from_slice(&3u16.to_le_bytes()); // SHORT
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&6u16.to_le_bytes()); // value 6
        tiff.extend_from_slice(&0u16.to_le_bytes()); // pad
        tiff.extend_from_slice(&0x8769u16.to_le_bytes()); // Exif sub-IFD pointer
        tiff.extend_from_slice(&4u16.to_le_bytes()); // LONG
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&(sub_off as u32).to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes()); // next-IFD
        tiff.extend_from_slice(&1u16.to_le_bytes()); // 1 sub-IFD entry
        tiff.extend_from_slice(&0x9003u16.to_le_bytes()); // DateTimeOriginal
        tiff.extend_from_slice(&2u16.to_le_bytes()); // ASCII
        tiff.extend_from_slice(&20u32.to_le_bytes());
        tiff.extend_from_slice(&(val_off as u32).to_le_bytes());
        tiff.extend_from_slice(b"2020:01:02 03:04:05\0");
        assert_eq!(tiff.len(), val_off + 20);

        let mut jpg = vec![0xFF, 0xD8];
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        jpg.extend_from_slice(&[0xFF, 0xE1]);
        jpg.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
        jpg.extend_from_slice(&app1);
        jpg.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08]); // SOF0 len 17, precision 8
        jpg.extend_from_slice(&3024u16.to_be_bytes()); // height
        jpg.extend_from_slice(&4000u16.to_be_bytes()); // width
        jpg.extend_from_slice(&[0x01, 0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01]); // 1 comp + filler
        jpg.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02]);

        let m = jpeg_meta(&jpg, 50.0).unwrap();
        assert_eq!((m.width, m.height), (4000, 3024));
        assert_eq!(m.orientation, 6);
        assert_eq!(m.exif_ts.as_deref(), Some("2020:01:02 03:04:05"));
        assert!(m.created > 50.0); // EXIF time won over mtime
        assert!(jpeg_meta(&jpg[..20], 0.0).is_none());
    }

    #[test]
    fn uuid_shape() {
        let u = new_uuid();
        assert_eq!(u.len(), 36);
        assert_eq!(u.as_bytes()[14], b'4');
        assert!(u
            .chars()
            .all(|c| c == '-' || c.is_ascii_digit() || c.is_ascii_uppercase()));
    }

    #[test]
    fn pk_allocation() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE Z_PRIMARYKEY (Z_ENT INTEGER, Z_NAME TEXT, Z_MAX INTEGER);
             CREATE TABLE ZASSET (Z_PK INTEGER PRIMARY KEY);
             INSERT INTO Z_PRIMARYKEY VALUES (3, 'Asset', 100);
             INSERT INTO ZASSET VALUES (150);",
        )
        .unwrap();
        assert_eq!(next_pk(&conn, "Asset", "ZASSET").unwrap(), 151);
        bump_pk(&conn, "Asset", 151).unwrap();
        let zmax: i64 = conn
            .query_row(
                "SELECT Z_MAX FROM Z_PRIMARYKEY WHERE Z_NAME='Asset'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(zmax, 151);
    }

    #[test]
    fn insert_survives_journal_trigger() {
        let state_cols: String = ASSET_STATES
            .iter()
            .map(|(c, _)| format!("{c} INTEGER"))
            .collect::<Vec<_>>()
            .join(", ");
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(&format!(
            "CREATE TABLE Z_PRIMARYKEY (Z_ENT INTEGER, Z_NAME TEXT, Z_MAX INTEGER);
             CREATE TABLE ZCLOUDMASTER (Z_PK INTEGER PRIMARY KEY, Z_ENT, Z_OPT,
                ZCLOUDLOCALSTATE INTEGER, ZFULLSIZEJPEGSOURCE INTEGER, ZIMPORTEDBY INTEGER,
                ZPLACEHOLDERSTATE INTEGER, ZVIDEOFRAMERATE INTEGER, ZPROXYSTATE INTEGER,
                ZCREATIONDATE REAL, ZIMPORTDATE REAL, ZCLOUDMASTERGUID TEXT,
                ZIMPORTEDBYBUNDLEIDENTIFIER TEXT, ZIMPORTEDBYDISPLAYNAME TEXT,
                ZMEDIAMETADATATYPE TEXT, ZORIGINALFILENAME TEXT, ZORIGINALORIENTATION INTEGER,
                ZUNIFORMTYPEIDENTIFIER TEXT);
             CREATE TABLE ZASSET (Z_PK INTEGER PRIMARY KEY, Z_ENT, Z_OPT, ZCOMPLETE, ZKIND,
                ZPLAYBACKSTYLE, ZSAVEDASSETTYPE, ZHEIGHT INTEGER, ZWIDTH INTEGER,
                ZORIENTATION INTEGER, ZDURATION REAL, ZADDEDDATE REAL, ZDATECREATED REAL,
                ZMODIFICATIONDATE REAL, ZSORTTOKEN REAL, ZDIRECTORY TEXT, ZFILENAME TEXT,
                ZUNIFORMTYPEIDENTIFIER TEXT, ZUUID TEXT, ZCLOUDASSETGUID TEXT,
                ZORIGINALCOLORSPACE TEXT, ZTHUMBNAILINDEX INTEGER, ZMASTER INTEGER,
                ZADDITIONALATTRIBUTES INTEGER, ZEXTENDEDATTRIBUTES INTEGER, {state_cols});
             CREATE TABLE ZADDITIONALASSETATTRIBUTES (Z_PK INTEGER PRIMARY KEY, Z_ENT, Z_OPT, ZALLOWEDFORANALYSIS, ZDATECREATEDSOURCE, ZORIGINALFILESIZE INTEGER, ZORIGINALHEIGHT INTEGER, ZORIGINALWIDTH INTEGER, ZORIGINALORIENTATION INTEGER, ZEXIFTIMESTAMPSTRING TEXT, ZORIGINALFILENAME TEXT, ZASSET INTEGER);
             CREATE TABLE ZEXTENDEDATTRIBUTES (Z_PK INTEGER PRIMARY KEY, Z_ENT, Z_OPT, ZORIENTATION INTEGER, ZDATECREATED REAL, ZASSET INTEGER);
             INSERT INTO Z_PRIMARYKEY VALUES (3,'Asset',0),(1,'AdditionalAssetAttributes',0),(28,'ExtendedAttributes',0),(15,'CloudMaster',0);
             -- a row pushed by the old version (state columns NULL) must get normalized
             INSERT INTO ZASSET (Z_PK, Z_ENT, ZDIRECTORY, ZFILENAME, ZMASTER) VALUES (50, 3, 'DCIM/100APPLE', 'IMG_0001.JPG', 5);
             INSERT INTO ZCLOUDMASTER (Z_PK, Z_ENT) VALUES (5, 15);
             CREATE TRIGGER jt AFTER INSERT ON ZASSET BEGIN SELECT NSCoreDataTriggerUpdateAffectedObjectValue('ZASSET', NEW.Z_ENT, NEW.Z_PK, 'x', 0); END;",
        ))
        .unwrap();
        let photo = NewPhoto {
            filename: "IMG_0952.JPG".into(),
            uuid: "AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE".into(),
            uti: "public.jpeg",
            meta: PhotoMeta {
                width: 1920,
                height: 1080,
                orientation: 6,
                created: 100.0,
                exif_ts: Some("2026:11:25 12:00:00".into()),
            },
            file_size: 42,
        };
        let pks = insert_photos(&conn, &[photo]).unwrap();
        assert_eq!(pks.len(), 1);
        let (h, w, master, tr, vis, cls, guid): (i64, i64, i64, i64, i64, i64, String) = conn
            .query_row(
                "SELECT ZHEIGHT, ZWIDTH, ZMASTER, ZTRASHEDSTATE, ZVISIBILITYSTATE, ZCLOUDLOCALSTATE, ZCLOUDASSETGUID FROM ZASSET WHERE Z_PK=?1",
                [&pks[0]],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .unwrap();
        assert_eq!((h, w), (1920, 1080)); // orientation 6: display dims swapped
        assert_eq!((tr, vis, cls), (0, 0, 1));
        assert_eq!(guid.len(), 36);
        // the stale row was repaired in the same pass
        let (tr2, guid2): (i64, Option<String>) = conn
            .query_row(
                "SELECT ZTRASHEDSTATE, ZCLOUDASSETGUID FROM ZASSET WHERE Z_PK=50",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(tr2, 0);
        assert!(guid2.is_some());
        // master carries the synced bookkeeping values and a 28-char guid
        let (ls, mg): (i64, String) = conn
            .query_row(
                "SELECT ZCLOUDLOCALSTATE, ZCLOUDMASTERGUID FROM ZCLOUDMASTER WHERE Z_PK=?",
                [master],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(ls, 3);
        assert_eq!(mg.len(), 28);
    }

    #[test]
    fn master_guid_shape() {
        let g = new_master_guid();
        assert_eq!(g.len(), 28);
        assert!(g
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/'));
        assert_ne!(g, new_master_guid());
    }

    /// Dry-run against a real schema: `PHOTODB=/path/to/Photos.sqlite-copy
    /// cargo test -- --ignored real_schema` — catches column-name drift
    /// between this code and whatever iOS shipped, without touching a phone.
    #[test]
    #[ignore = "set PHOTODB to a Photos.sqlite copy"]
    fn insert_against_real_schema() {
        let path = std::env::var("PHOTODB").expect("PHOTODB env var");
        let conn = Connection::open(&path).unwrap();
        let photo = NewPhoto {
            filename: "IMG_9999.JPG".into(),
            uuid: new_uuid(),
            uti: "public.jpeg",
            meta: PhotoMeta {
                width: 3840,
                height: 2160,
                orientation: 1,
                created: 817333654.0,
                exif_ts: None,
            },
            file_size: 12345,
        };
        let pks = insert_photos(&conn, &[photo]).unwrap();
        let (tr, vis, cls, thumb, guid): (i64, i64, i64, i64, String) = conn
            .query_row(
                "SELECT ZTRASHEDSTATE, ZVISIBILITYSTATE, ZCLOUDLOCALSTATE, ZTHUMBNAILINDEX, ZCLOUDASSETGUID FROM ZASSET WHERE Z_PK=?1",
                [&pks[0]],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!((tr, vis, cls), (0, 0, 1));
        assert!(thumb > 0);
        assert_eq!(guid.len(), 36);
        println!("real-schema insert ok, asset pk {}", pks[0]);
    }
}
