//! Two-way additive sync between a local music folder and the phone.
//!
//! Device filenames are opaque hashes, so identity is the normalized
//! (artist, title) pair from tags. Sync never deletes: a track missing on
//! one side is copied to the other.

use crate::library::{self, NewTrack};
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Lowercase alphanumeric-only identity for a track.
pub fn track_key(artist: &str, title: &str) -> String {
    let norm = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(|c| c.to_lowercase())
            .collect()
    };
    format!("{}\u{1}{}", norm(artist), norm(title))
}

struct LocalFile {
    path: PathBuf,
    tags: crate::tags::Tags,
}

pub async fn run(dir: &Path, dry_run: bool) -> Result<()> {
    anyhow::ensure!(
        dir.is_dir(),
        "music folder {} not found (set it in Settings)",
        dir.display()
    );
    let paths = crate::collect_audio(&[dir.to_path_buf()])?;
    anyhow::ensure!(!paths.is_empty(), "no audio files under {}", dir.display());
    let all_tags = crate::tags::read_all(&paths);
    let mut local = Vec::with_capacity(paths.len());
    for (p, tags) in paths.iter().zip(all_tags) {
        local.push(LocalFile {
            path: p.clone(),
            tags,
        });
    }

    let link = crate::device::find_device().await?;
    let mut afc = crate::device::afc(&link).await?;
    let mut np = crate::device::notification_proxy(&link).await?;
    let work = std::env::temp_dir().join(format!("iphonemagic-{}", std::process::id()));
    let db = library::pull_db(&mut afc, &work).await?;
    let conn = rusqlite::Connection::open(&db)?;
    let phone = library::list_tracks(&conn)?;

    let local_keys: HashSet<String> = local
        .iter()
        .map(|l| track_key(&l.tags.artist, &l.tags.title))
        .collect();
    let phone_keys: HashSet<String> = phone
        .iter()
        .map(|t| track_key(&t.artist, &t.title))
        .collect();

    let to_phone: Vec<&LocalFile> = local
        .iter()
        .filter(|l| !phone_keys.contains(&track_key(&l.tags.artist, &l.tags.title)))
        .collect();
    let to_computer: Vec<library::TrackRow> = phone
        .iter()
        .filter(|t| !t.location.is_empty() && !local_keys.contains(&track_key(&t.artist, &t.title)))
        .cloned()
        .collect();
    let mut phone_by_key: HashMap<String, &library::TrackRow> = HashMap::new();
    for track in &phone {
        phone_by_key
            .entry(track_key(&track.artist, &track.title))
            .or_insert(track);
    }
    let mut artwork_repairs = Vec::new();
    for local_file in &local {
        let Some(artwork) = local_file.tags.artwork.as_ref() else {
            continue;
        };
        if artwork.data.is_empty() {
            continue;
        }
        let Some(track) =
            phone_by_key.get(&track_key(&local_file.tags.artist, &local_file.tags.title))
        else {
            continue;
        };
        if !library::track_has_artwork(&conn, track.item_pid)? {
            artwork_repairs.push((local_file, *track));
        }
    }

    println!("music sync — {}", dir.display());
    println!(
        "phone {} track(s) · computer {} file(s)",
        phone.len(),
        local.len()
    );
    println!();
    println!("to phone ({}):", to_phone.len());
    for l in &to_phone {
        let name = l
            .path
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        println!(
            "  {} — {} [{}]  ({})",
            l.tags.artist, l.tags.title, l.tags.album, name
        );
    }
    println!("to computer ({}):", to_computer.len());
    for t in &to_computer {
        println!("  {} — {} [{}]", t.artist, t.title, t.album);
    }
    println!("artwork to repair ({}):", artwork_repairs.len());
    for (local_file, track) in &artwork_repairs {
        let name = local_file
            .path
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        println!("  {} — {} ({})", track.artist, track.title, name);
    }
    println!();

    if dry_run {
        println!("dry run — nothing was changed");
        drop(conn);
        let _ = std::fs::remove_dir_all(&work);
        return Ok(());
    }
    let writes_db = !to_phone.is_empty() || !artwork_repairs.is_empty();
    anyhow::ensure!(writes_db || !to_computer.is_empty(), "already in sync");

    if writes_db {
        crate::device::post_sync_started(&mut np).await;
    }
    let mut new_tracks = Vec::with_capacity(to_phone.len());
    for l in &to_phone {
        let meta = std::fs::metadata(&l.path)?;
        let ext = l.path.extension().and_then(|e| e.to_str()).unwrap_or("mp3");
        new_tracks.push(NewTrack {
            title: l.tags.title.clone(),
            artist: l.tags.artist.clone(),
            album: l.tags.album.clone(),
            genre: l.tags.genre.clone(),
            track_number: l.tags.track_number,
            disc_number: l.tags.disc_number,
            year: l.tags.year,
            duration_ms: l.tags.duration_ms,
            file_size: meta.len() as i64,
            location: library::device_filename(ext),
            artwork: l.tags.artwork.clone(),
        });
    }
    for (l, t) in to_phone.iter().zip(&new_tracks) {
        library::upload_track(&mut afc, &l.path, &t.location).await?;
        println!("uploaded {} -> {}", l.path.display(), t.location);
    }
    let mut artwork_uploads = library::artwork_assets(&new_tracks);
    let mut seen_artwork: HashSet<String> = artwork_uploads
        .iter()
        .map(|asset| asset.relative_path.clone())
        .collect();
    for (local_file, _) in &artwork_repairs {
        if let Some(artwork) = &local_file.tags.artwork {
            let asset = library::artwork_asset(artwork);
            if seen_artwork.insert(asset.relative_path.clone()) {
                artwork_uploads.push(asset);
            }
        }
    }
    for asset in &artwork_uploads {
        library::upload_artwork(&mut afc, asset).await?;
    }
    let pids = if new_tracks.is_empty() {
        Vec::new()
    } else {
        library::insert_tracks(&conn, &new_tracks)?
    };
    for (local_file, track) in &artwork_repairs {
        if let Some(artwork) = &local_file.tags.artwork {
            let asset = library::artwork_asset(artwork);
            library::ensure_track_artwork(&conn, track.item_pid, track.album_pid, &asset)?;
        }
    }
    library::mark_local_tracks_available(&conn)?;
    let downloaded = crate::export::export_tracks(&mut afc, &conn, &to_computer, dir).await?;
    drop(conn);
    if writes_db {
        library::push_db(&mut afc, &db).await?;
        crate::device::post_sync_finished(&mut np).await;
    }
    println!(
        "synced: {} track(s) to phone, {} file(s) to computer, {} artwork item(s) repaired",
        pids.len(),
        downloaded,
        artwork_repairs.len()
    );
    let _ = std::fs::remove_dir_all(&work);
    Ok(())
}
