//! # Local music scan + catalogue diff
//!
//! The A-library header and the wizard preview need "how much would change?"
//! numbers. This module scans the configured local music folder once (cached
//! on `FilesApp`, keyed by folder + catalogue identity) and matches files to
//! phone tracks by normalized title. Matching is deliberately best-effort —
//! local filenames are messy — so the UI labels the counts with `≈`. The
//! authoritative add-only decision still happens inside rustunes at sync time.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::catalog::TrackJson;
use crate::gui::settings::SyncDirection;
use crate::gui::FilesApp;

#[derive(Clone)]
pub struct LocalFile {
    pub path: PathBuf,
    pub size: u64,
    /// ID3/FLAC/MP4 tags when present (lofty); filename heuristics fill the
    /// gap for untagged files.
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// Duration from lofty properties (0 when unreadable).
    pub duration_ms: u32,
}

#[derive(Clone, Default)]
pub struct LocalScan {
    pub dir: PathBuf,
    pub catalog_pid: u64,
    pub catalog_tracks: usize,
    pub files: Vec<LocalFile>,
    /// Per phone-track index: the local file that best matches, when found.
    pub matched_local: Vec<Option<PathBuf>>,
    /// Local files with no phone match (would be added to the phone).
    pub local_only: Vec<LocalFile>,
    /// Phone-track indexes with no local match (would be exported to this computer).
    pub phone_only: Vec<usize>,
    /// Local files matched to at least one phone track.
    pub matched_files: HashSet<PathBuf>,
    /// Distinct tagged albums / artists across the local files.
    pub album_count: usize,
    pub artist_count: usize,
}

/// Display artist for a file: its tag, else the "Artist - Title"
/// filename prefix, else "-". Shared by the local views and counts.
pub(crate) fn fallback_artist(f: &LocalFile) -> String {
    if let Some(a) = &f.artist {
        return a.clone();
    }
    let stem = f
        .path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    match stem.split_once(" - ") {
        Some((artist, _)) => artist.trim().to_string(),
        None => "-".to_string(),
    }
}

/// Display album for a file: its tag, else the containing folder
/// name, else "-" for files at the music root.
pub(crate) fn fallback_album(f: &LocalFile, root: &Path) -> String {
    if let Some(al) = &f.album {
        return al.clone();
    }
    match f.path.parent() {
        Some(p) if p != root => p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "-".to_string()),
        _ => "-".to_string(),
    }
}

/// Distinct (artist, album) groups and artists across all files,
/// using the same fallbacks as the local views so the rail/header
/// counts match what the Albums grid actually groups.
fn tag_counts(files: &[LocalFile], root: &Path) -> (usize, usize) {
    let mut artists: HashSet<String> = HashSet::new();
    let mut albums: HashSet<(String, String)> = HashSet::new();
    for f in files {
        let artist = norm(&fallback_artist(f));
        artists.insert(artist.clone());
        albums.insert((artist, norm(&fallback_album(f, root))));
    }
    (albums.len(), artists.len())
}

impl LocalScan {
    pub fn matched_count(&self) -> usize {
        self.matched_local.iter().filter(|m| m.is_some()).count()
    }
}

pub struct DiffCounts {
    pub add: usize,
    pub keep: usize,
}

/// Direction-aware counts for the A header plan line and the wizard preview.
pub fn counts_for(dir: SyncDirection, scan: &LocalScan) -> DiffCounts {
    let keep = scan.matched_count();
    let add = match dir {
        SyncDirection::LocalToPhone => scan.local_only.len(),
        SyncDirection::PhoneToLocal => scan.phone_only.len(),
        SyncDirection::TwoWay => scan.local_only.len() + scan.phone_only.len(),
    };
    DiffCounts { add, keep }
}

/// Lowercase alphanumeric-only form: "Rolling in the Deep" -> "rollinginthedeep".
pub fn norm(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// Candidate normalized titles for one local filename stem. Covers the common
/// shapes: bare titles, "Artist - Title", and titles with "(Official Video)"
/// style suffixes.
pub fn title_candidates(stem: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: &str| {
        let n = norm(s);
        if !n.is_empty() && !out.contains(&n) {
            out.push(n);
        }
    };
    push(stem);
    let cut = stem.split(['(', '[']).next().unwrap_or(stem);
    push(cut);
    for cand in [stem, cut] {
        if let Some((_, rest)) = cand.split_once(" - ") {
            push(rest);
        }
        if let Some((_, last)) = cand.rsplit_once(" - ") {
            push(last);
        }
    }
    out
}

const AUDIO_EXTS: [&str; 6] = ["mp3", "m4a", "flac", "wav", "ogg", "aac"];

/// Best-effort tag read (title, artist, album); untagged/unreadable files
/// simply yield `None`s and fall back to filename candidates.
fn read_tags(path: &Path) -> (Option<String>, Option<String>, Option<String>, u32) {
    use lofty::prelude::*;
    let Ok(tagged) = lofty::read_from_path(path) else {
        return (None, None, None, 0);
    };
    let duration_ms = tagged
        .properties()
        .duration()
        .as_millis()
        .min(u32::MAX as u128) as u32;
    let Some(tag) = tagged.primary_tag() else {
        return (None, None, None, duration_ms);
    };
    let clean = |v: Option<std::borrow::Cow<'_, str>>| {
        v.map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
    };
    (
        clean(tag.title()),
        clean(tag.artist()),
        clean(tag.album()),
        duration_ms,
    )
}

/// Recursively collect audio files under `dir` (missing dir -> empty).
pub fn scan_dir(dir: &Path) -> Vec<LocalFile> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| AUDIO_EXTS.iter().any(|x| x.eq_ignore_ascii_case(e)))
                .unwrap_or(false)
            {
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                let (title, artist, album, duration_ms) = read_tags(&path);
                out.push(LocalFile {
                    path,
                    size,
                    title,
                    artist,
                    album,
                    duration_ms,
                });
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

fn phone_keys(t: &TrackJson) -> (String, String) {
    (
        norm(&t.title),
        norm(&format!("{} {}", t.artist, t.title)),
    )
}

/// Match scanned files against the phone catalogue by normalized title.
pub fn build_scan(
    dir: PathBuf,
    catalog_pid: u64,
    tracks: &[TrackJson],
    files: Vec<LocalFile>,
) -> LocalScan {
    let keys: Vec<(String, String)> = tracks.iter().map(phone_keys).collect();
    let phone_key_set: HashSet<&str> = keys
        .iter()
        .flat_map(|(a, b)| [a.as_str(), b.as_str()])
        .collect();

    let file_cands: Vec<Vec<String>> = files
        .iter()
        .map(|f| {
            let stem = f
                .path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let mut cands = title_candidates(&stem);
            if let Some(t) = &f.title {
                let n = norm(t);
                if !n.is_empty() && !cands.contains(&n) {
                    cands.push(n);
                }
            }
            if let (Some(a), Some(t)) = (&f.artist, &f.title) {
                let n = norm(&format!("{a} {t}"));
                if !n.is_empty() && !cands.contains(&n) {
                    cands.push(n);
                }
            }
            cands
        })
        .collect();

    let mut file_matched: Vec<bool> = file_cands
        .iter()
        .map(|cs| cs.iter().any(|c| phone_key_set.contains(c.as_str())))
        .collect();

    let mut matched_local: Vec<Option<PathBuf>> = vec![None; tracks.len()];
    let mut used_files: HashSet<usize> = Default::default();
    for (i, (title_key, full_key)) in keys.iter().enumerate() {
        if let Some(pos) = file_cands.iter().position(|cs| {
            cs.iter()
                .any(|c| c == title_key || c == full_key)
        }) {
            matched_local[i] = Some(files[pos].path.clone());
            used_files.insert(pos);
        }
    }

    // Second pass: tracks the sync engine imported may carry a
    // rewritten title (its tag normalization differs from lofty's
    // read), so title matching misses them. The engine preserves
    // the original filename on the device — match those by
    // normalized filename stem instead.
    for (i, t) in tracks.iter().enumerate() {
        if matched_local[i].is_some() {
            continue;
        }
        let Some(afc_path) = &t.afc_path else { continue };
        let Some(afc_stem) = std::path::Path::new(afc_path)
            .file_stem()
            .map(|s| norm(&s.to_string_lossy()))
        else {
            continue;
        };
        if afc_stem.len() < 4 {
            continue;
        }
        let hit = files.iter().enumerate().find(|(pos, f)| {
            !used_files.contains(pos)
                && f.path
                    .file_stem()
                    .map(|s| norm(&s.to_string_lossy()) == afc_stem)
                    .unwrap_or(false)
        });
        if let Some((pos, f)) = hit {
            matched_local[i] = Some(f.path.clone());
            used_files.insert(pos);
            file_matched[pos] = true;
        }
    }

    // Third pass: engine-imported tracks arrive under short-code
    // filenames (e.g. VCDU.mp3) with possibly rewritten titles, so
    // neither title nor filename matching can find them. Duration
    // (within 2s) + approximate size is a strong identity signal.
    for (i, tr) in tracks.iter().enumerate() {
        if matched_local[i].is_some() || tr.total_time_ms == 0 {
            continue;
        }
        let hit = files.iter().enumerate().find(|(pos, f)| {
            if used_files.contains(pos) || f.duration_ms == 0 {
                return false;
            }
            let d_dur = (f.duration_ms as i64 - tr.total_time_ms as i64).abs();
            if d_dur > 2_000 {
                return false;
            }
            if tr.file_size == 0 || f.size == 0 {
                return true; // duration-only signal
            }
            let d_size = (f.size as f64 - tr.file_size as f64).abs();
            d_size <= (tr.file_size as f64 * 0.02).max(65_536.0)
        });
        if let Some((pos, f)) = hit {
            matched_local[i] = Some(f.path.clone());
            used_files.insert(pos);
            file_matched[pos] = true;
        }
    }

    let phone_only: Vec<usize> = matched_local
        .iter()
        .enumerate()
        .filter(|(_, m)| m.is_none())
        .map(|(i, _)| i)
        .collect();
    let local_only: Vec<LocalFile> = files
        .iter()
        .zip(file_matched.iter())
        .filter(|(_, m)| !**m)
        .map(|(f, _)| f.clone())
        .collect();

    let (album_count, artist_count) = tag_counts(&files, &dir);
    let matched_files: HashSet<PathBuf> =
        matched_local.iter().filter_map(|p| p.clone()).collect();
    LocalScan {
        dir,
        catalog_pid,
        catalog_tracks: tracks.len(),
        files,
        matched_local,
        local_only,
        phone_only,
        matched_files,
        album_count,
        artist_count,
    }
}

impl FilesApp {
    /// Cached local scan, recomputed when the music folder or the loaded
    /// catalogue changes. Returns `None` until a folder is configured.
    pub fn ensure_local_scan(&mut self) -> Option<&LocalScan> {
        let dir = self.settings.music_dir.clone();
        if dir.as_os_str().is_empty() {
            self.local_scan = None;
            return None;
        }
        let catalog = self.catalog.clone();
        let (pid, n) = catalog
            .as_ref()
            .map(|c| (c.db_pid, c.tracks.len()))
            .unwrap_or((0, 0));
        let stale = match &self.local_scan {
            None => true,
            Some(s) => s.dir != dir || s.catalog_pid != pid || s.catalog_tracks != n,
        };
        if stale {
            let files = scan_dir(&dir);
            let scan = match &catalog {
                Some(c) => build_scan(dir.clone(), pid, &c.tracks, files),
                None => {
                    let (album_count, artist_count) = tag_counts(&files, &dir);
                    LocalScan {
                        dir: dir.clone(),
                        catalog_pid: pid,
                        catalog_tracks: 0,
                        files: files.clone(),
                        matched_local: Vec::new(),
                        local_only: files,
                        phone_only: Vec::new(),
                        matched_files: HashSet::new(),
                        album_count,
                        artist_count,
                    }
                }
            };
            self.local_scan = Some(scan);
        }
        self.local_scan.as_ref()
    }

    /// Local path matching a phone track (by catalogue index), if scanned.
    pub fn local_path_for_track(&self, idx: usize) -> Option<&Path> {
        self.local_scan
            .as_ref()
            .and_then(|s| s.matched_local.get(idx))
            .and_then(|p| p.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(title: &str, artist: &str) -> TrackJson {
        TrackJson {
            sync_id: 1,
            title: title.into(),
            artist: artist.into(),
            album: String::new(),
            album_artist: String::new(),
            genre: None,
            composer: None,
            track_number: 0,
            track_count: 0,
            disc_number: 1,
            disc_count: 0,
            year: 0,
            total_time_ms: 0,
            file_size: 0,
            is_compilation: false,
            content_rating: 0,
            content_rating_level: 0,
            available_locally: true,
            afc_path: None,
            playback: crate::catalog::PlaybackJson {
                play_count_user: 0,
                play_count_recent: 0,
                skip_count_user: 0,
                skip_count_recent: 0,
                has_been_played: false,
                user_rating: 0,
                liked_state: 0,
            },
        }
    }

    #[test]
    fn candidates_cover_common_filename_shapes() {
        let c = title_candidates("Adele - Rolling in the Deep (Official Music Video)");
        assert!(c.contains(&norm("Rolling in the Deep")));
        assert!(c.contains(&norm("Adele - Rolling in the Deep (Official Music Video)")));
        let bare = title_candidates("Karma Police");
        assert!(bare.contains(&norm("karma police")));
    }

    #[test]
    fn diff_counts_match_local_and_phone_only() {
        let tracks = vec![track("Karma Police", "Radiohead"), track("Only On Phone", "Nobody")];
        let files = vec![
            LocalFile {
                path: PathBuf::from("/m/Radiohead - Karma Police.mp3"),
                size: 1,
                title: Some("Karma Police".into()),
                artist: Some("Radiohead".into()),
                album: Some("OK Computer".into()),
                duration_ms: 0,
            },
            LocalFile {
                path: PathBuf::from("/m/New Song.mp3"),
                size: 1,
                title: Some("New Song".into()),
                artist: Some("Nobody".into()),
                album: Some("Singles".into()),
                duration_ms: 0,
            },
        ];
        let scan = build_scan(PathBuf::from("/m"), 7, &tracks, files);
        assert_eq!(scan.matched_count(), 1);
        assert_eq!(scan.local_only.len(), 1);
        assert_eq!(scan.phone_only, vec![1]);
        assert_eq!(counts_for(SyncDirection::LocalToPhone, &scan).add, 1);
        assert_eq!(counts_for(SyncDirection::PhoneToLocal, &scan).add, 1);
        assert_eq!(counts_for(SyncDirection::TwoWay, &scan).add, 2);
        assert_eq!(counts_for(SyncDirection::TwoWay, &scan).keep, 1);
        assert_eq!(scan.album_count, 2);
        assert_eq!(scan.artist_count, 2);
        assert!(scan
            .matched_files
            .contains(&PathBuf::from("/m/Radiohead - Karma Police.mp3")));
    }


    #[test]
    fn matches_by_duration_and_size_when_engine_renames_file() {
        // Engine-imported track: short-code filename + rewritten
        // title. Neither title nor filename matching can find it;
        // duration + size can.
        let mut t = track("ABANDON (Engine Title)", "Someone Else");
        t.afc_path = Some("/iTunes_Control/Music/F03/VCDU.mp3".into());
        t.total_time_ms = 200_000;
        t.file_size = 5_000_000;
        let mut other = track("Other Song", "Nobody");
        other.total_time_ms = 300_000;
        other.file_size = 9_000_000;
        let tracks = vec![t, other];
        let files = vec![LocalFile {
            path: PathBuf::from("/m/Abandon Ship (Galactix Remix).mp3"),
            size: 5_050_000,
            title: Some("Abandon Ship (Galactix Remix)".into()),
            artist: Some("Rotan".into()),
            album: Some("This is Dubstep 2016".into()),
            duration_ms: 201_500,
        }];
        let scan = build_scan(PathBuf::from("/m"), 7, &tracks, files);
        assert_eq!(scan.matched_count(), 1);
        assert_eq!(scan.phone_only, vec![1]);
        assert!(scan.local_only.is_empty());
    }

    #[test]
    fn matches_by_device_filename_when_phone_title_differs() {
        // Engine-rewritten phone title doesn't match any local tag,
        // but the preserved on-device filename does.
        let mut t = track("Abandon Ship", "Someone Else");
        t.afc_path = Some(
            "/iTunes_Control/Music/F03/Abandon Ship (Galactix Remix).mp3".into(),
        );
        let tracks = vec![t];
        let files = vec![LocalFile {
            path: PathBuf::from("/m/Abandon Ship (Galactix Remix).mp3"),
            size: 1,
            title: Some("Abandon Ship (Galactix Remix)".into()),
            artist: Some("Rotan".into()),
            album: Some("This is Dubstep 2016".into()),
            duration_ms: 0,
        }];
        let scan = build_scan(PathBuf::from("/m"), 7, &tracks, files);
        assert_eq!(scan.matched_count(), 1);
        assert!(scan.phone_only.is_empty());
        assert!(scan.local_only.is_empty());
    }
}
