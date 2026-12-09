//! # Library staging: mirror the iPhone's `iTunes_Control` to a local temp dir,
//! then run libopod's real CDB/SQLite parsers against it.
//!
//! The original manager did exactly this: `CTM_Backup/` next to `iTunesCDB` was its staging
//! area for atomic rewrite. We do the same trick in `/tmp/iphonemagic-library/`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use ios_core::ConnectedDevice;

use crate::afc;

/// On-device paths for the library state.
pub const ITUNES_CONTROL: &str = "/iTunes_Control/iTunes";
pub const MEDIA_LIBRARY_SQLITE: &str = "/iTunes_Control/iTunes/MediaLibrary.sqlitedb";
pub const ITUNES_CDB: &str = "/iTunes_Control/iTunes/iTunesCDB";

/// Local staging root for the current session.
pub const STAGING_ROOT: &str = "/tmp/iphonemagic-library";

/// Pull every file we need and store it under the staging root.
/// Returns the list of local staging files.
pub async fn stage_library(conn: &ConnectedDevice) -> Result<Vec<PathBuf>> {
    let mut client = afc::open_conn(conn)
        .await
        .with_context(|| format!("unable to open afc service for staging"))?;

    let mut out = Vec::new();
    let root = Path::new(STAGING_ROOT);
    std::fs::create_dir_all(root).with_context(|| format!("mkdir {:?}", root))?;

    // Files we stage. The "main" (binary) iTunes database is the same name
    // across iPod & iPhone firmware!
    let files: &[&str] = &[
        "/iTunes_Control/iTunes/iTunesCDB",
        "/iTunes_Control/iTunes/MediaLibrary.sqlitedb",
    ];

    for remote in files {
        let local_path = root.join(
            remote
                .trim_start_matches('/')
                .replace('/', "_") /* /iTunes_Control/iTunes/iTunesCDB -> iTunes_Control_iTunes_iTunesCDB */,
        );
        println!(
            "staging: {} → {}",
            remote,
            local_path.file_name().unwrap().to_string_lossy()
        );
        let bytes = afc::pull_file(&mut client, remote)
            .await
            .with_context(|| format!("pulling {remote}"))?;
        std::fs::write(&local_path, &bytes)
            .with_context(|| format!("writing to {:?}", local_path))?;
        out.push(local_path);
    }
    Ok(out)
}
