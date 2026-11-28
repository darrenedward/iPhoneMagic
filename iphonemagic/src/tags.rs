//! Unified tag reading for mp3 (id3) and m4a (mp4 atoms).

use std::path::Path;

#[derive(Clone)]
pub struct Tags {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub year: i64,
    pub track_number: i64,
    pub disc_number: i64,
    pub duration_ms: f64,
    pub artwork: Option<Artwork>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artwork {
    pub mime_type: String,
    pub data: Vec<u8>,
}

fn clean(s: Option<&str>) -> String {
    s.unwrap_or_default().trim().to_string()
}

/// Read tags for a batch of files. Untagged rips get their artist/title
/// orientation guessed per folder: whichever side of the " - " repeats
/// across siblings is the artist (titles are nearly always distinct).
/// Ambiguous folders default to "Artist - Title".
pub fn read_all(paths: &[std::path::PathBuf]) -> Vec<Tags> {
    use std::collections::HashMap;
    let mut by_dir: HashMap<std::path::PathBuf, Vec<usize>> = HashMap::new();
    for (i, p) in paths.iter().enumerate() {
        let dir = p.parent().map(|d| d.to_path_buf()).unwrap_or_default();
        by_dir.entry(dir).or_default().push(i);
    }
    let mut result: Vec<Option<Tags>> = vec![None; paths.len()];
    for (_dir, idxs) in by_dir {
        let stems: Vec<String> = idxs
            .iter()
            .map(|&i| {
                paths[i]
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
            .collect();
        let artist_on_right = guess_artist_on_right(&stems);
        for &i in &idxs {
            result[i] = Some(read_oriented(&paths[i], artist_on_right));
        }
    }
    result.into_iter().map(|t| t.unwrap()).collect()
}

/// Like [`read`], but the filename fallback treats "A - B" as
/// "Title - Artist" when `artist_on_right` is true.
pub fn read_oriented(path: &Path, artist_on_right: bool) -> Tags {
    let fallback = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut t = Tags {
        title: fallback,
        artist: String::new(),
        album: String::new(),
        genre: String::new(),
        year: 0,
        track_number: 0,
        disc_number: 1,
        duration_ms: 0.0,
        artwork: None,
    };
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "mp3" => {
            if let Ok(tag) = id3::Tag::read_from_path(path) {
                use id3::TagLike;
                set_if_nonempty(&mut t.title, clean(tag.title()));
                t.artist = clean(tag.artist());
                t.album = clean(tag.album());
                t.genre = clean(tag.genre());
                t.year = tag.year().unwrap_or(0) as i64;
                t.track_number = tag.track().unwrap_or(0) as i64;
                t.disc_number = tag.total_discs().unwrap_or(1).max(1) as i64;
                t.duration_ms = tag.duration().map(|d| d as f64).unwrap_or(0.0);
                t.artwork = id3_artwork(&tag);
            }
            // No TLEN in the tag: estimate from the MPEG frames instead so
            // the phone shows a real duration rather than 0:00.
            if t.duration_ms <= 0.0 {
                t.duration_ms = estimate_mp3_duration_ms(path).unwrap_or(0.0);
            }
        }
        "m4a" | "mp4" => {
            if let Ok(tag) = mp4ameta::Tag::read_from_path(path) {
                set_if_nonempty(&mut t.title, clean(tag.title()));
                t.artist = clean(tag.artist());
                t.album = clean(tag.album());
                t.genre = clean(tag.genre());
                t.year = tag.year().and_then(|y| y.parse().ok()).unwrap_or(0);
                let (num, _) = tag.track();
                t.track_number = num.unwrap_or(0) as i64;
                let (disc, _) = tag.disc();
                t.disc_number = disc.unwrap_or(1).max(1) as i64;
                t.duration_ms = tag.duration().as_secs_f64() * 1000.0;
                t.artwork = tag.artwork().map(|image| Artwork {
                    mime_type: match image.fmt {
                        mp4ameta::ImgFmt::Jpeg => "image/jpeg",
                        mp4ameta::ImgFmt::Png => "image/png",
                        mp4ameta::ImgFmt::Bmp => "image/bmp",
                    }
                    .to_string(),
                    data: image.data.to_vec(),
                });
            }
        }
        _ => {}
    }
    // Untagged files (YouTube rips): derive artist/title from the filename.
    if t.artist.is_empty() {
        let (artist, title) = parse_filename_oriented(&t.title, artist_on_right);
        t.artist = artist;
        t.title = title;
    }
    t
}

fn id3_artwork(tag: &id3::Tag) -> Option<Artwork> {
    use id3::frame::PictureType;

    let picture = tag
        .pictures()
        .find(|picture| picture.picture_type == PictureType::CoverFront)
        .or_else(|| tag.pictures().next())?;
    if picture.data.is_empty() {
        return None;
    }
    Some(Artwork {
        mime_type: picture.mime_type.clone(),
        data: picture.data.clone(),
    })
}

/// "Artist - Title (Official Video)" -> ("Artist", "Title"); with
/// `artist_on_right`, "Title - Artist" (yt-dlp channel order) instead.
/// "Title ｜ Artist" (YouTube style) -> ("Artist", "Title") either way.
fn parse_filename_oriented(stem: &str, artist_on_right: bool) -> (String, String) {
    let stem = stem.trim();
    if let Some(idx) = stem.find(" - ") {
        let left = stem[..idx].trim();
        let right = stem[idx + 3..].trim();
        return if artist_on_right {
            (right.to_string(), strip_video_junk(left))
        } else {
            (left.to_string(), strip_video_junk(right))
        };
    }
    for sep in ['｜', '|'] {
        if let Some(idx) = stem.rfind(sep) {
            let title = strip_video_junk(stem[..idx].trim());
            let artist = stem[idx + sep.len_utf8()..].trim().to_string();
            return (artist, title);
        }
    }
    (String::new(), strip_video_junk(stem))
}

/// Vote across a folder's " - " filenames: the side whose value repeats
/// most is the artist. Needs at least two repeats to beat the
/// "Artist - Title" default, so mixed folders stay on the default.
fn guess_artist_on_right(stems: &[String]) -> bool {
    use std::collections::HashMap;
    let mut left: HashMap<String, usize> = HashMap::new();
    let mut right: HashMap<String, usize> = HashMap::new();
    for stem in stems {
        let Some(idx) = stem.find(" - ") else {
            continue;
        };
        *left
            .entry(stem[..idx].trim().to_ascii_lowercase())
            .or_default() += 1;
        *right
            .entry(stem[idx + 3..].trim().to_ascii_lowercase())
            .or_default() += 1;
    }
    let lmax = left.values().max().copied().unwrap_or(0);
    let rmax = right.values().max().copied().unwrap_or(0);
    rmax >= 2 && rmax > lmax
}

/// Drop "(Official Video)" / "[Official Audio]" style brackets anywhere in
/// the title; "(feat. ...)" brackets are kept.
fn strip_video_junk(title: &str) -> String {
    const MARKERS: [&str; 7] = [
        "official",
        "video",
        "audio",
        "lyric",
        "visualizer",
        "4k",
        "hd",
    ];
    let mut out = String::with_capacity(title.len());
    let mut chars = title.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '(' || c == '[' {
            let closer = if c == '(' { ')' } else { ']' };
            let rest = &title[i + 1..];
            if let Some(end) = rest.find(closer) {
                let inner = rest[..end].to_ascii_lowercase();
                if MARKERS.iter().any(|m| inner.contains(m)) {
                    // skip the bracketed junk
                    for _ in 0..end {
                        chars.next();
                    }
                    // skip the closer itself
                    chars.next();
                    // collapse the doubled space left behind
                    if out.ends_with(' ') && chars.peek().map_or(false, |(_, c)| *c == ' ') {
                        chars.next();
                    }
                    continue;
                }
            }
        }
        out.push(c);
    }
    out.trim().to_string()
}

fn set_if_nonempty(dst: &mut String, src: String) {
    if !src.is_empty() {
        *dst = src;
    }
}

/// Estimate an mp3's duration: honour a Xing/Info frame count when present,
/// else assume CBR from the first frame's bitrate over the audio data size.
fn estimate_mp3_duration_ms(path: &Path) -> Option<f64> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let mut head = [0u8; 10];
    f.read_exact(&mut head).ok()?;
    let mut audio_start = 0u64;
    if &head[..3] == b"ID3" {
        // syncsafe 28-bit size
        audio_start = 10
            + ((head[6] as u64 & 0x7f) << 21
                | (head[7] as u64 & 0x7f) << 14
                | (head[8] as u64 & 0x7f) << 7
                | (head[9] as u64 & 0x7f));
    }
    let file_len = f.metadata().ok()?.len();
    // minus id3v1 tail if present is unknowable here; 128 is a safe shave
    let audio_len = file_len.saturating_sub(audio_start).saturating_sub(128);
    f.seek(SeekFrom::Start(audio_start)).ok()?;
    let mut buf = vec![0u8; 4096];
    let n = f.read(&mut buf).ok()?;
    mp3_duration_from_scan(&buf[..n], audio_len)
}

/// Pure parse: find the first valid MPEG frame header in `scan` and compute
/// duration in ms for `audio_len` bytes of audio.
fn mp3_duration_from_scan(scan: &[u8], audio_len: u64) -> Option<f64> {
    const V1_L3: [u32; 15] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
    ];
    const V2_L3: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let mut i = 0;
    let hdr = loop {
        if i + 4 > scan.len() {
            return None;
        }
        let b1 = scan[i + 1];
        let b2 = scan[i + 2];
        let valid = scan[i] == 0xFF
            && b1 & 0xE0 == 0xE0 // sync
            && (b1 >> 3) & 0b11 != 0b01 // version not reserved
            && (b1 >> 1) & 0b11 != 0b00 // layer not reserved
            && b2 >> 4 != 0 // bitrate not free
            && b2 >> 4 != 0b1111 // bitrate not invalid
            && (b2 >> 2) & 0b11 != 0b11; // samplerate not reserved
        if valid {
            break &scan[i..];
        }
        i += 1;
    };
    let ver_mpeg1 = (hdr[1] >> 3) & 0b11 == 0b11;
    let layer3 = (hdr[1] >> 1) & 0b11 == 0b01;
    if !layer3 {
        return None; // Layer I/II rare for music files; bail rather than guess
    }
    let bitrate_idx = (hdr[2] >> 4) as usize;
    let sr_idx = ((hdr[2] >> 2) & 0b11) as usize;
    let (kbit, samples_per_frame, sample_rate) = if ver_mpeg1 {
        (V1_L3[bitrate_idx], 1152u32, [44100, 48000, 32000][sr_idx])
    } else {
        (V2_L3[bitrate_idx], 576, [22050, 24000, 16000][sr_idx])
    };
    if kbit == 0 {
        return None;
    }
    // VBR: a Xing/Info header carries the exact frame count.
    let mono = (hdr[3] >> 6) == 0b11;
    let xoff = match (ver_mpeg1, mono) {
        (true, false) => 36,
        (true, true) => 21,
        (false, false) => 21,
        (false, true) => 13,
    };
    if hdr.len() >= xoff + 12 {
        let tag = &hdr[xoff..xoff + 4];
        if tag == b"Xing" || tag == b"Info" {
            let flags =
                u32::from_be_bytes([hdr[xoff + 4], hdr[xoff + 5], hdr[xoff + 6], hdr[xoff + 7]]);
            if flags & 1 != 0 {
                let frames = u32::from_be_bytes([
                    hdr[xoff + 8],
                    hdr[xoff + 9],
                    hdr[xoff + 10],
                    hdr[xoff + 11],
                ]);
                if frames > 0 {
                    return Some(
                        frames as f64 * samples_per_frame as f64 / sample_rate as f64 * 1000.0,
                    );
                }
            }
        }
    }
    // CBR estimate: bytes * 8 bits / (kbit/s) = ms.
    Some(audio_len as f64 * 8.0 / kbit as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artist_dash_title() {
        let (a, t) = parse_filename_oriented(
            "Mark Ronson - Uptown Funk (Official Video) ft. Bruno Mars",
            false,
        );
        assert_eq!(a, "Mark Ronson");
        assert_eq!(t, "Uptown Funk ft. Bruno Mars");
    }

    #[test]
    fn title_dash_artist() {
        let (a, t) = parse_filename_oriented("What A Beautiful Name - Hillsong Worship", true);
        assert_eq!(a, "Hillsong Worship");
        assert_eq!(t, "What A Beautiful Name");
    }

    #[test]
    fn youtube_pipe_order() {
        let (a, t) = parse_filename_oriented(
            "Been So Good (feat. Tiffany Hudson) ｜ Elevation Worship",
            false,
        );
        assert_eq!(a, "Elevation Worship");
        assert_eq!(t, "Been So Good (feat. Tiffany Hudson)");
    }

    #[test]
    fn keeps_feat_brackets() {
        let (_, t) = parse_filename_oriented("X - Name (feat. Selena Gomez)", false);
        assert_eq!(t, "Name (feat. Selena Gomez)");
    }

    #[test]
    fn no_artist() {
        let (a, t) = parse_filename_oriented("Just A Song [Official Audio]", false);
        assert_eq!(a, "");
        assert_eq!(t, "Just A Song");
    }

    #[test]
    fn folder_votes_artist_right() {
        let stems: Vec<String> = [
            "What A Beautiful Name - Hillsong Worship",
            "Another in the Room - Hillsong Worship",
            "King of Kings - Hillsong Worship",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert!(guess_artist_on_right(&stems));
    }

    #[test]
    fn folder_votes_artist_left() {
        let stems: Vec<String> = [
            "Coldplay - Yellow",
            "Coldplay - Viva La Vida",
            "Coldplay - The Scientist",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert!(!guess_artist_on_right(&stems));
    }

    #[test]
    fn mixed_folder_stays_default() {
        // Real-world worship folder: every dash side distinct -> ambiguous.
        let stems: Vec<String> = [
            "What A Beautiful Name - Hillsong Worship",
            "Top Praise and Worship Songs 2025 Playlist - Nonstop Christian Gospel Songs",
            "Praise and Worship Songs 2025 - Best Morning Worship Songs Playlist - I Speak Jesus",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert!(!guess_artist_on_right(&stems));
    }

    #[test]
    fn mp3_cbr_estimate() {
        // MPEG1 Layer III, 128 kbps, 44100 Hz, no Xing -> CBR math.
        // 4 MiB of audio * 8 / 128 kbps = 262144 ms.
        let mut scan = [0u8; 64];
        scan[0] = 0xFF;
        scan[1] = 0xFB; // sync + MPEG1 + Layer III
        scan[2] = 0x90; // 128 kbps, 44100 Hz
        scan[3] = 0x00; // stereo
        let ms = mp3_duration_from_scan(&scan, 4 * 1024 * 1024).unwrap();
        assert!((ms - 262_144.0).abs() < 1.0, "{ms}");
    }

    #[test]
    fn mp3_xing_frame_count() {
        // Same header + Xing at stereo/MPEG1 offset 36, frames flag, 1000 frames
        // -> 1000 * 1152 / 44100 s.
        let mut scan = [0u8; 64];
        scan[0] = 0xFF;
        scan[1] = 0xFB;
        scan[2] = 0x90;
        scan[3] = 0x00;
        scan[36..40].copy_from_slice(b"Xing");
        scan[40..44].copy_from_slice(&1u32.to_be_bytes());
        scan[44..48].copy_from_slice(&1000u32.to_be_bytes());
        let ms = mp3_duration_from_scan(&scan, 4 * 1024 * 1024).unwrap();
        assert!((ms - 26_122.4).abs() < 1.0, "{ms}");
    }

    #[test]
    fn reads_embedded_id3_artwork() {
        use id3::frame::{Content, Picture, PictureType};
        use id3::{Frame, TagLike, Version};

        let path = std::env::temp_dir().join(format!(
            "iphonemagic-artwork-test-{}.mp3",
            std::process::id()
        ));
        let image = vec![0xff, 0xd8, 0xff, 0xd9];
        let mut tag = id3::Tag::new();
        tag.set_title("Artwork test");
        tag.add_frame(Frame::with_content(
            "APIC",
            Content::Picture(Picture {
                mime_type: "image/jpeg".to_string(),
                picture_type: PictureType::CoverFront,
                description: String::new(),
                data: image.clone(),
            }),
        ));
        std::fs::File::create(&path).unwrap();
        tag.write_to_path(&path, Version::Id3v24).unwrap();

        let parsed = read_oriented(&path, false);
        assert_eq!(parsed.artwork.unwrap().data, image);
        std::fs::remove_file(path).unwrap();
    }
}
