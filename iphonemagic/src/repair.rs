//! Library repair: link on-device music files to their iCloud-restored
//! metadata rows in MediaLibrary.sqlitedb.

use anyhow::{Context, Result};
use rusqlite::Connection;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct FileTrack {
    pub filename: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: f64,
    pub file_size: u64,
}

#[derive(Debug, Clone)]
pub struct LibRow {
    pub item_pid: i64,
    pub title: String,
    pub artist: String,
    pub album: String,
}

#[derive(Debug)]
pub struct MatchPlan {
    pub item_pid: i64,
    pub filename: String,
    pub file_size: u64,
    pub duration_ms: f64,
}

pub fn scan_music_dir(dir: &Path) -> Result<Vec<FileTrack>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("mp3") {
            continue;
        }
        let filename = entry.file_name().to_string_lossy().into_owned();
        let meta = std::fs::metadata(&path)?;
        let mut t = FileTrack {
            filename,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            duration_ms: 0.0,
            file_size: meta.len(),
        };
        match id3::Tag::read_from_path(&path) {
            Ok(tag) => {
                use id3::TagLike;
                t.title = tag.title().unwrap_or_default().trim().to_string();
                t.artist = tag.artist().unwrap_or_default().trim().to_string();
                t.album = tag.album().unwrap_or_default().trim().to_string();
                t.duration_ms = tag.duration().map(|d| d as f64).unwrap_or(0.0);
            }
            Err(e) => {
                eprintln!("warn: no id3 tag in {}: {e}", path.display());
            }
        }
        out.push(t);
    }
    Ok(out)
}

pub fn load_library(db: &Path) -> Result<Vec<LibRow>> {
    let conn = Connection::open_with_flags(
        db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("open {}", db.display()))?;
    let mut stmt = conn.prepare(
        "SELECT i.item_pid, COALESCE(e.title,''), COALESCE(ia.item_artist,''), COALESCE(a.album,'')
         FROM item i
         JOIN item_extra e ON e.item_pid = i.item_pid
         LEFT JOIN item_artist ia ON ia.item_artist_pid = i.item_artist_pid
         LEFT JOIN album a ON a.album_pid = i.album_pid
         WHERE e.location = '' AND e.file_size = 0",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok(LibRow {
                item_pid: r.get(0)?,
                title: r.get(1)?,
                artist: r.get(2)?,
                album: r.get(3)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Normalise for matching: lowercase, strip non-alphanumerics, collapse spaces.
pub fn norm(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for c in s.chars().flat_map(|c| c.to_lowercase()) {
        if c.is_alphanumeric() {
            out.push(c);
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_string()
}

pub fn match_tracks<'a>(
    files: &'a [FileTrack],
    rows: &'a [LibRow],
) -> (Vec<MatchPlan>, Vec<&'a FileTrack>, Vec<&'a LibRow>) {
    use std::collections::HashMap;
    let mut by_key: HashMap<(String, String), Vec<&LibRow>> = HashMap::new();
    for r in rows {
        by_key
            .entry((norm(&r.title), norm(&r.artist)))
            .or_default()
            .push(r);
    }
    let mut used: std::collections::HashSet<i64> = std::collections::HashSet::new();
    let mut plans = Vec::new();
    let mut unmatched_files = Vec::new();
    for f in files {
        let key = (norm(&f.title), norm(&f.artist));
        match by_key.get(&key).and_then(|cands| {
            cands
                .iter()
                .find(|r| !used.contains(&r.item_pid))
                .or_else(|| cands.first())
        }) {
            Some(row) if !used.contains(&row.item_pid) => {
                used.insert(row.item_pid);
                plans.push(MatchPlan {
                    item_pid: row.item_pid,
                    filename: f.filename.clone(),
                    file_size: f.file_size,
                    duration_ms: f.duration_ms,
                });
            }
            _ => unmatched_files.push(f),
        }
    }
    let unmatched_rows = rows
        .iter()
        .filter(|r| !used.contains(&r.item_pid))
        .collect();
    (plans, unmatched_files, unmatched_rows)
}

pub fn plan_sql(
    plans: &[MatchPlan],
    base_location_id: i64,
    base_location_path: &str,
) -> Vec<String> {
    let mut sql = vec![format!(
        "INSERT OR IGNORE INTO base_location (base_location_id, path) VALUES ({base_location_id}, '{base_location_path}')"
    )];
    for p in plans {
        sql.push(format!(
            "UPDATE item SET base_location_id = {b} WHERE item_pid = {pid}",
            b = base_location_id,
            pid = p.item_pid
        ));
        sql.push(format!(
            "UPDATE item_extra SET location = '{f}', file_size = {sz}, total_time_ms = {dur}, media_kind = 1, location_kind_id = 1 WHERE item_pid = {pid}",
            f = p.filename,
            sz = p.file_size,
            dur = p.duration_ms,
            pid = p.item_pid
        ));
    }
    sql
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization() {
        assert_eq!(norm("Hello, It's Me!"), "hello it s me");
    }

    #[test]
    fn matching_basics() {
        let files = vec![FileTrack {
            filename: "A1.mp3".into(),
            title: "Hello It's Me".into(),
            artist: "Todd Rundgren".into(),
            album: String::new(),
            duration_ms: 180000.0,
            file_size: 4320000,
        }];
        let rows = vec![LibRow {
            item_pid: 42,
            title: "Hello It's Me".into(),
            artist: "Todd Rundgren".into(),
            album: String::new(),
        }];
        let (plans, uf, ur) = match_tracks(&files, &rows);
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].item_pid, 42);
        assert!(uf.is_empty() && ur.is_empty());
        let sql = plan_sql(&plans, 5000, "iTunes_Control/Music/Iany");
        assert!(sql[1].contains("UPDATE item SET base_location_id = 5000"));
        assert!(sql[2].contains("location = 'A1.mp3'"));
        assert!(!sql[2].contains("bit_rate"));
    }
}
