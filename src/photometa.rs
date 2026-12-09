//! JPEG/PNG metadata parsing for photo push: dimensions, EXIF
//! orientation and capture time, matching the values the device
//! records in Photos.sqlite at insert time.

use std::path::Path;

#[derive(Clone, Debug)]
pub struct PhotoMeta {
    pub width: i64,
    pub height: i64,
    pub orientation: i64,
    /// Clip duration in seconds (videos; 0 for stills).
    pub duration: f64,
    /// Apple-epoch seconds (2001-01-01 base).
    pub created: f64,
    pub exif_ts: Option<String>,
}

fn apple_from_mtime(p: &Path) -> f64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64() - 978_307_200.0)
        .unwrap_or_else(crate::photopush::apple_now)
}

/// "2024:05:01 10:20:30" -> Apple epoch seconds (treated as UTC; EXIF
/// carries no zone, so order within one camera stays correct).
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
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + h * 3600 + mi * 60 + sec) as f64 - 978_307_200.0)
}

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
        duration: 0.0,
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
        duration: 0.0,
        created: mtime,
        exif_ts: None,
    })
}


/// HEIC/HEIF/video metadata via ffprobe (lofty has no HEIF parser):
/// dimensions + container duration; dates fall back to mtime.
fn ffprobe_meta(path: &Path, mtime: f64) -> Option<PhotoMeta> {
    let out = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=width,height,codec_type",
            "-show_entries",
            "format=duration",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let stream = v["streams"]
        .as_array()?
        .iter()
        .find(|s| s["codec_type"] == "video")?;
    let width = stream["width"].as_i64()?;
    let height = stream["height"].as_i64()?;
    if width <= 0 || height <= 0 {
        return None;
    }
    let duration = v["format"]["duration"]
        .as_str()
        .and_then(|d| d.parse::<f64>().ok())
        .unwrap_or(0.0);
    Some(PhotoMeta {
        width,
        height,
        orientation: 1,
        duration,
        created: mtime,
        exif_ts: None,
    })
}

/// Parse one local image/video file into push metadata (None = skip).
pub fn meta_for_file(path: &Path) -> Option<(PhotoMeta, i64)> {
    let mtime = apple_from_mtime(path);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(ext.as_str(), "heic" | "heif" | "mov" | "mp4" | "m4v") {
        let size = std::fs::metadata(path).ok()?.len() as i64;
        return ffprobe_meta(path, mtime).map(|m| (m, size));
    }
    let data = std::fs::read(path).ok()?;
    let size = data.len() as i64;
    let meta = if data.starts_with(b"\xFF\xD8") {
        jpeg_meta(&data, mtime)?
    } else {
        png_meta(&data, mtime)?
    };
    Some((meta, size))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exif_time_parse() {
        let t = exif_to_apple("2024:05:01 10:20:30").unwrap();
        assert!((t - (1714558830.0 - 978_307_200.0)).abs() < 1.0, "{t}");
        assert!(exif_to_apple("not a date").is_none());
        assert!(exif_to_apple("2024:13:01 10:20:30").is_none());
    }

    #[test]
    fn png_dims() {
        let mut buf = b"\x89PNG\r\n\x1a\n".to_vec();
        buf.extend_from_slice(&0u32.to_be_bytes());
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
        // TIFF layout: hdr(8) + IFD0[count(2)+2 entries(24)+next(4)]
        // + sub-IFD[count(2)+entry(12)] + value(20)
        let sub_off = 8 + 2 + 24 + 4; // 38
        let val_off = sub_off + 2 + 12; // 52
        let mut tiff: Vec<u8> = Vec::new();
        tiff.extend_from_slice(b"II*\0");
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&0x0112u16.to_le_bytes());
        tiff.extend_from_slice(&3u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&6u16.to_le_bytes());
        tiff.extend_from_slice(&0u16.to_le_bytes());
        tiff.extend_from_slice(&0x8769u16.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&(sub_off as u32).to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x9003u16.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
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
        jpg.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08]);
        jpg.extend_from_slice(&3024u16.to_be_bytes());
        jpg.extend_from_slice(&4000u16.to_be_bytes());
        jpg.extend_from_slice(&[0x01, 0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x01, 0x03, 0x11, 0x01]);
        jpg.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02]);

        let m = jpeg_meta(&jpg, 50.0).unwrap();
        assert_eq!((m.width, m.height), (4000, 3024));
        assert_eq!(m.orientation, 6);
        assert_eq!(m.exif_ts.as_deref(), Some("2020:01:02 03:04:05"));
        let expected = exif_to_apple("2020:01:02 03:04:05").unwrap();
        assert!((m.created - expected).abs() < 1.0);
    }
}
