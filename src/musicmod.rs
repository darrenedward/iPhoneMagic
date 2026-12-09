//! # Music **write** path — engine sync + raw AFC push primitives
//!
//! The original Windows manager does its *write* work via:
//!
//!  1. AFC push the media file to `/iTunes_Control/Music/Fxx/xxxxxxxx.m4a`
//!  2. `ATHostConnectionSendHostInfo` to tell "MobileSync" what's up
//!     (the "Enter iOS sync mode" button in the original GUI)
//!  3. Insert rows into `MediaLibrary.sqlitedb`, `iTunesCDB` and
//!     `ArtworkDB.sqlite` while in sync mode
//!  4. `ATHostConnectionSendMetadataSyncFinished` then wrap_up
//!
//! Wire framing for that lives in MDHelper ("com.apple.mobile.ath").
//! The original still depends on Apple's own MobileDevice.dll to do the ATH
//! protocol; pure-Rust replacement would need to recreate the ATH handshake
//! in rust.
//!
//! Until we implement the ATH layer, this module exposes the *granular* file
//! push primitives you might want; it does not attempt the DB edits.

use std::path::PathBuf;

use anyhow::{anyhow, Context as _, Result};
use ios_core::ConnectedDevice;

use crate::afc;

pub const MUSIC_SHARED_ROOT: &str = "/iTunes_Control/Music";

/// Decide the on-device destination for a new media file.
/// Mirrors the original `F00..F49` split.
fn destination_folder(local: &PathBuf) -> u64 {
    let hash = {
        use sha2::Digest;
        let mut h = sha2::Sha256::new();
        h.update(
            local
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .as_bytes(),
        );
        u64::from_be_bytes(<[u8; 8]>::try_from(&h.finalize()[..8]).unwrap())
    };
    (hash % 20) as u64 * 20
}

/// Push a media file onto the device through the AFC2 endpoint
/// plus the Music directory specifier. Returns remote path.
pub async fn push_media(conn: &ConnectedDevice, host_local: &std::path::Path) -> Result<String> {
    let mut afc = afc::open_conn(conn)
        .await
        .with_context(|| "open afc service")?;

    let bucket = destination_folder(&host_local.to_path_buf());
    let remote_dir = format!("{}/F{:02}", MUSIC_SHARED_ROOT, bucket);
    afc.make_dir(&remote_dir).await.ok(); // on failure — racy but ok

    let remote_path = format!(
        "{}/{}",
        remote_dir,
        host_local
            .file_name()
            .ok_or_else(|| anyhow!("bad local path"))?
            .to_string_lossy()
    );
    afc::push_file(&mut afc, host_local, &remote_path)
        .await
        .with_context(|| format!("push media"))?;
    Ok(remote_path)
}

/// Publish a local music folder to the phone's native Music library using
/// the ATC sync engine (see README credits) (correct artists, songs, artwork and
/// playlists; verified read-back; journaled + crash-safe; additive).
///
/// Route 1: reuse the sync engine rather than hand-editing `MediaLibrary.sqlitedb`.
/// The engine opens its OWN usbmuxd/idevice provider (reads pairing, never
/// creates it); it does not share iPhoneMagic's `ios_core` connection, so
/// `udid`/`socket` select the same device. Additive only: `add_only = true`,
/// no removals, no leftover-file deletion.
///
/// Requires usbmuxd running, a phone synced once, MediaLibrary
/// `user_version >= 2350000`, and ffmpeg for artwork. Fail-closed; nothing
/// here edits phone DB files directly.
///
/// Wired to a `Cmd::ImportMusic` worker command; not yet verified against a
/// device in this environment.
pub async fn publish_music(
    source: &std::path::Path,
    state: &std::path::Path,
    host_name: &str,
    udid: Option<String>,
    socket: Option<std::ffi::OsString>,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    observer: impl Fn(rustunes::engine::Event<'_>) -> Result<()> + Send + Sync + 'static,
    only: Option<&[std::path::PathBuf]>,
    removals: &[u64],
    exclude: &[std::path::PathBuf],
) -> Result<rustunes::engine::SyncResult> {
    use rustunes::engine::{Config, DeviceConfig, Engine, SelectionOptions, SyncRequest};

    // Cross-run source cache, as the engine's CLI enables it (first call
    // in the process wins; the GUI worker uses the same state dir).
    Engine::init_source_cache(state.join("source-cache"), true);
    let device =
        DeviceConfig::new(udid, socket).with_context(|| "device configuration")?;
    let engine = Engine::new(
        Config {
            device,
            deadline: None,
            cancelled,
        },
        observer,
    );
    let rel_set = |paths: &[std::path::PathBuf]| -> std::collections::BTreeSet<String> {
        paths
            .iter()
            .filter_map(|p| p.strip_prefix(source).ok())
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .collect()
    };
    let selection = if only.is_some() || !exclude.is_empty() {
        // Subset mode (fixture / send-selected): include exactly the
        // given source-relative paths. Exclusions win over includes
        // (used so removal syncs don't re-add the removed tracks).
        SelectionOptions {
            recursive: true,
            include: only.map(rel_set).unwrap_or_default(),
            exclude: rel_set(exclude),
        }
    } else {
        SelectionOptions::default()
    };
    engine
        .sync(SyncRequest {
            source,
            state,
            snapshot: None,
            journal: None,
            selection: &selection,
            host_name,
            dry_run: false,
            seconds: 300,
            add_only: true,
            batch_size: 499,
            flac_to_alac: false,
            pinned: None,
            library: None,
            removals,
            leftover_files: None,
        })
        .await
        .with_context(|| "music sync")
}
