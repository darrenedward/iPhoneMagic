//! Export music from the phone's library to local files (iPhone -> PC).

use crate::library::TrackRow;
use idevice::services::afc::opcode::AfcFopenMode;
use idevice::services::afc::AfcClient;
use rusqlite::Connection;
use std::collections::HashMap;
use std::path::Path;

/// Download each track with a file on the device, named "Artist - Title.ext".
/// Cloud-only tracks (empty location) are skipped. Returns files written.
pub async fn export_tracks(
    afc: &mut AfcClient,
    conn: &Connection,
    tracks: &[TrackRow],
    out_dir: &Path,
) -> anyhow::Result<usize> {
    let mut base_paths: HashMap<i64, String> = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT base_location_id, path FROM base_location")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (id, path) = row?;
            base_paths.insert(id, path.trim_end_matches('/').to_string());
        }
    }
    std::fs::create_dir_all(out_dir)?;
    let mut used: Vec<String> = Vec::new();
    let mut count = 0usize;
    for t in tracks {
        if t.location.is_empty() {
            continue; // Apple Music cloud row, no file to copy
        }
        let Some(base) = base_paths.get(&t.base_location_id) else {
            eprintln!(
                "warn: {} — unknown base_location_id {}, skipped",
                t.title, t.base_location_id
            );
            continue;
        };
        let remote = format!("{base}/{}", t.location);
        let ext = t
            .location
            .rsplit('.')
            .next()
            .filter(|e| !e.is_empty() && *e != t.location)
            .unwrap_or("m4a")
            .to_ascii_lowercase();
        let stem = if t.artist.is_empty() {
            sanitize(&t.title)
        } else {
            sanitize(&format!("{} - {}", t.artist, t.title))
        };
        let name = unique_name(&mut used, &stem, &ext);
        let path = out_dir.join(&name);
        let mut fd = match afc.open(&remote, AfcFopenMode::RdOnly).await {
            Ok(fd) => fd,
            Err(e) => {
                eprintln!("warn: could not open {remote}: {e}");
                continue;
            }
        };
        let data = fd.read_entire().await?;
        fd.close().await?;
        std::fs::write(&path, &data)?;
        count += 1;
        println!("exported {} ({} MiB)", name, data.len() / 1048576);
    }
    Ok(count)
}

/// Strip characters that are awkward in local filenames.
fn sanitize(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| match c {
            '/' | '\0' => '-',
            ':' => ' ',
            _ => c,
        })
        .collect();
    out.truncate(out.trim_end().len());
    if out.chars().count() > 180 {
        out = out.chars().take(180).collect();
    }
    out.trim().to_string()
}

/// "Name.ext", then "Name (2).ext", "Name (3).ext", ...
fn unique_name(used: &mut Vec<String>, stem: &str, ext: &str) -> String {
    let mut candidate = if ext.is_empty() {
        stem.to_string()
    } else {
        format!("{stem}.{ext}")
    };
    let mut n = 2;
    while used.contains(&candidate) {
        candidate = if ext.is_empty() {
            format!("{stem} ({n})")
        } else {
            format!("{stem} ({n}).{ext}")
        };
        n += 1;
    }
    used.push(candidate.clone());
    candidate
}
