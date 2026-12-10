//! # GUI worker thread
//!
//! Owns the device connection and serializes every blocking command through
//! an mpsc queue so the egui frame never stalls.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use ios_core::ConnectedDevice;

use crate::afc;
use crate::catalog::{self, CatalogJson};
use crate::gui::settings;

/// Event channel sender that also wakes the egui event loop.
/// Without the repaint request, worker events sit queued until
/// the next OS input event — e.g. device plug/unplug transitions
/// from the presence poll never reach the UI on a quiet window.
#[derive(Clone)]
pub struct EventSender {
    inner: Sender<Event>,
    ctx: eframe::egui::Context,
}

impl EventSender {
    pub fn new(inner: Sender<Event>, ctx: eframe::egui::Context) -> Self {
        Self { inner, ctx }
    }

    pub fn send(&self, ev: Event) -> Result<(), std::sync::mpsc::SendError<Event>> {
        let r = self.inner.send(ev);
        self.ctx.request_repaint();
        r
    }
}

/// Identity shown on the rail device card (prototype-style).
#[derive(Clone)]
pub struct DeviceCard {
    pub name: String,
    pub ios: Option<String>,
    pub udid: String,
}

/// Embedded-video audio format: audio decode sessions resample to
/// this so the GUI sink has one fixed format.
pub const AUDIO_RATE: u32 = 48_000;
pub const AUDIO_CHANNELS: u16 = 2;

pub enum Cmd {
    Connect { udid: String },
    Navigate { path: String },
    ListPhotos { path: String },
    /// Pull iOS's cached JPEG preview for one camera-roll asset.
    PhotoThumb { photo_path: String },
    /// Pull one full-resolution original (viewer; may be HEIC).
    PhotoFull { photo_path: String },
    /// Stream-download one video original to the local cache for playback.
    PhotoPlay { state: PathBuf, photo_path: String },
    /// Download one phone track to the local cache for preview playback.
    MusicPreview { remote: String, local: PathBuf },
    /// Push local user playlists to the phone (locked DB surgery);
    /// each entry is (name, catalog sync_ids in order).
    MusicPlaylistsPush { state: PathBuf, playlists: Vec<(String, Vec<u64>)> },
    /// Start embedded playback of a local video file (ffmpeg decode).
    VideoPlay { local_path: PathBuf, ffmpeg: String },
    VideoPause,
    VideoResume,
    VideoStop,
    VideoSeek { seconds: f64 },
    /// List real phone albums from Photos.sqlite (read-only pull).
    PhotoAlbumsList { state: PathBuf, force: bool },
    /// Create/delete album or edit membership (sync-locked DB surgery).
    PhotoAlbumMutate { state: PathBuf, mutation: crate::photosync::AlbumMutation },
    /// Delete phone photos (DCIM paths) via locked DB surgery.
    PhotoDelete { state: PathBuf, paths: Vec<String> },
    /// Compute a directional photo-sync plan (preview counts).
    PhotoSyncPlan { state: PathBuf, photos_dir: PathBuf, dir: settings::SyncDirection, include_albums: bool },
    /// Execute a directional photo sync (additive, dedupe by name+size).
    PhotoSync { state: PathBuf, photos_dir: PathBuf, dir: settings::SyncDirection, include_albums: bool, confirmed: Vec<(PathBuf, String)>, cancel: std::sync::Arc<std::sync::atomic::AtomicBool> },
    /// Push local JPEG/PNG files into the phone photo library.
    PhotoPush { state: PathBuf, files: Vec<PathBuf> },
    /// Push local files into the library and link them into an album.
    PhotoPushAlbum { state: PathBuf, files: Vec<PathBuf>, target: crate::photosync::AlbumTarget },
    Pull { remote: String, local: PathBuf },
    Push { local: PathBuf, remote_dir: String },
    Catalog,
    Artwork { album_sync_id: u64, path: String },
    Export { sync_id: u64, out_dir: PathBuf },
    /// Additive sync-engine ATC music sync from a local folder. Explicit user action.
    ImportMusic { source: PathBuf, state: PathBuf, host_name: String, udid: Option<String>, socket: Option<std::ffi::OsString>, direction: settings::SyncDirection, cancel: std::sync::Arc<std::sync::atomic::AtomicBool>, only: Option<Vec<PathBuf>>, removals: Vec<u64>, exclude: Vec<PathBuf> },
    /// Read-only sync-engine device readiness report (Phase 5 preflight).
    CheckDevice { state: PathBuf, trace: PathBuf, udid: Option<String>, socket: Option<std::ffi::OsString> },
    /// Pull (local journal capture) + offline sync-engine plan for preview.
    PlanMusic { source: PathBuf, state: PathBuf, host_name: String, udid: Option<String>, socket: Option<std::ffi::OsString>, cancel: std::sync::Arc<std::sync::atomic::AtomicBool>, include: Option<Vec<String>> },
    /// Merge the selected Thunderbird address book into the contacts
    /// workspace (source read-only; workspace persisted in state dir).
    ContactsImportThunderbird { state: PathBuf, book: PathBuf, mode: crate::contacts::MergeMode },
    /// Write the workspace back into the selected Thunderbird book
    /// (backup first, additive upsert; Thunderbird must be closed).
    ContactsSyncToThunderbird { state: PathBuf, book: PathBuf },
    /// Read (but do not merge) the wizard's preview sources.
    ContactsPreview { state: PathBuf, book: Option<PathBuf>, read_phone: bool, udid: Option<String> },
    /// Pull all contacts from the iPhone (MobileSync) and merge them
    /// into the contacts workspace.
    ContactsImportPhone { state: PathBuf, udid: Option<String>, mode: crate::contacts::MergeMode, cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>> },
    /// Push workspace additions/updates (and explicitly listed
    /// iPhone deletions) to the iPhone; device ids assigned on the
    /// device are written back into the workspace.
    ContactsPushPhone { state: PathBuf, contacts: Vec<crate::contacts::Contact>, deleted: Vec<i64>, udid: Option<String>, cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>> },
    Quit,
}

/// Live sync-engine progress forwarded to the GUI progress window.
#[derive(Clone)]
pub struct MusicProgressEvent {
    pub phase: &'static str,
    pub current: usize,
    pub total: usize,
    pub detail: String,
}

/// Summary of a sync-engine offline plan, for the wizard preview.
#[derive(Clone, Default)]
pub struct PlanSummary {
    pub additions: usize,
    pub matched: usize,
    pub updates: usize,
    pub conflicts: usize,
    pub skipped: usize,
    pub first_addition: Option<String>,
    /// True when counts cover only the candidate subset we sent.
    pub subset: bool,
    pub skipped_sample: Vec<String>,
    pub error: Option<String>,
}

/// One probable duplicate for the wizard confirmation list:
/// not proven by the manifest, fingerprint match only.
#[derive(Clone)]
pub struct ProbableSummary {
    pub local: PathBuf,
    pub local_name: String,
    pub phone_remote: String,
    pub phone_name: String,
    pub reason: String,
    pub ambiguous: bool,
}

/// Preview counts/samples for the photo sync wizard.
#[derive(Clone)]
pub struct PhotoSyncPlanSummary {
    pub pull: usize,
    pub push: usize,
    pub album_pull: usize,
    pub album_push: usize,
    pub album_link: usize,
    pub skipped_existing: usize,
    pub skipped_nonpushable: usize,
    pub pull_samples: Vec<String>,
    pub push_samples: Vec<String>,
    pub probable: Vec<ProbableSummary>,
}

pub enum Event {
    MusicProgress(MusicProgressEvent),
    DeviceCheck(serde_json::Value),
    PlanPreview(PlanSummary),
    Entries(Vec<afc::FsEntry>),
    Photos { path: String, entries: Vec<afc::FsEntry> },
    /// Raw JPEG preview bytes for one photo, keyed by its DCIM path.
    PhotoThumb { photo_path: String, bytes: Vec<u8> },
    /// Full-resolution original bytes for the viewer, keyed by DCIM path.
    PhotoFull { photo_path: String, bytes: Vec<u8> },
    /// Video downloaded to a local cache file, ready to play.
    PhotoPlayReady { local_path: PathBuf },
    /// Phone track downloaded to the local cache, ready to play.
    MusicPreviewReady { local_path: PathBuf },
    /// Playback session started: duration + frame rate.
    VideoInfo { duration: f64, fps: f64 },
    /// One decoded RGB24 frame (640px wide), throttled to real time.
    VideoFrame { width: u32, height: u32, bytes: Vec<u8>, index: u64 },
    /// Playback reached the end of the file.
    VideoEnded,
    /// One decoded PCM chunk (s16le, AUDIO_RATE Hz, AUDIO_CHANNELS ch).
    VideoAudio { bytes: Vec<u8> },
    /// Audio decode reached EOF.
    VideoAudioEnded,
    /// Phone albums (id, title, count, member paths) from Photos.sqlite.
    PhotoAlbums(Vec<crate::photoalbums::AlbumInfo>),
    /// A photo push/mutation finished (message also sent as `Message`).
    PhotoOpDone(String),
    PhotoSyncPlanReady(PhotoSyncPlanSummary),
    /// Phone photo deletion finished; refresh grid + albums.
    PhotoDeleteDone,
    Message(String),
    /// `Some(card)` = connected (carries the rail card identity);
    /// `None` = disconnected.
    Online(Option<DeviceCard>),
    CatalogLoaded(CatalogJson),
    /// Additive sync-engine music sync finished; payload is a short status.
    MusicImportDone(String),
    /// Local playlist push (locked surgery) finished; payload is a
    /// short status. The GUI reloads the catalogue on this so the
    /// pushed playlists appear without a restart.
    MusicPlaylistsDone(String),
    /// Raw JPEG/PNG cover bytes for one album, streamed in after the
    /// catalogue so the UI can pop covers in as they arrive.
    Artwork { album_sync_id: u64, bytes: Vec<u8> },
    /// Contacts workspace after a Thunderbird import/merge.
    ContactsLoaded(Vec<crate::contacts::Contact>),
    /// Unmerged preview reads for the contacts sync wizard.
    ContactsPreview { tb: Vec<crate::contacts::Contact>, phone: Vec<crate::contacts::Contact>, error: Option<String> },
    Exported(String),
}

pub fn run(cmd_rx: Receiver<Cmd>, event_tx: EventSender) {
    // Large worker stacks: engine async frames (snapshot capture
    // etc.) overflowed the default 2MiB tokio worker stacks.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(64 * 1024 * 1024)
        .build()
        .expect("tokio rt");
    rt.block_on(async move {
        let mut connected: Option<ConnectedDevice> = None;
        let mut video: Option<VideoSession> = None;
        let mut wanted_udid = String::new();
        let mut online_emitted = false;
        let mut list_err_streak = 0u32;
        loop {
            // Idle poll: detect plug/unplug without a command, so a
            // replugged phone reconnects (and the GUI reloads the
            // catalogue) instead of needing an app restart.
            let cmd = match cmd_rx.recv_timeout(std::time::Duration::from_secs(3)) {
                Ok(c) => c,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    poll_presence(
                        &mut connected,
                        &event_tx,
                        &wanted_udid,
                        &mut online_emitted,
                        &mut list_err_streak,
                    )
                    .await;
                    continue;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            };
            match cmd {
                Cmd::Connect { udid } => {
                    wanted_udid = udid.clone();
                    handle_connect(&mut connected, &event_tx, &udid).await;
                    online_emitted = connected.is_some();
                }
                Cmd::Navigate { path } => {
                    handle_navigate(&connected, &event_tx, &path).await;
                }
                Cmd::ListPhotos { path } => {
                    handle_list_photos(&connected, &event_tx, &path).await;
                }
                Cmd::PhotoThumb { photo_path } => {
                    handle_photo_thumb(&connected, &event_tx, &photo_path).await;
                }
                Cmd::PhotoFull { photo_path } => {
                    handle_photo_full(&connected, &event_tx, &photo_path).await;
                }
                Cmd::PhotoPlay { state, photo_path } => {
                    handle_photo_play(&connected, &event_tx, &state, &photo_path).await;
                }
                Cmd::MusicPreview { remote, local } => {
                    handle_music_preview(&connected, &event_tx, &remote, &local).await;
                }
                Cmd::MusicPlaylistsPush { state, playlists } => {
                    handle_music_playlists_push(&connected, &event_tx, &state, &playlists).await;
                }
                Cmd::PhotoAlbumsList { state, force } => {
                    handle_photo_albums_list(&connected, &event_tx, &state, force).await;
                }
                Cmd::PhotoAlbumMutate { state, mutation } => {
                    handle_photo_album_mutate(&connected, &event_tx, &state, mutation).await;
                }
                Cmd::PhotoDelete { state, paths } => {
                    handle_photo_delete(&connected, &event_tx, &state, &paths).await;
                }
                Cmd::PhotoSyncPlan { state, photos_dir, dir, include_albums } => {
                    handle_photo_sync_plan(&connected, &event_tx, &state, &photos_dir, dir, include_albums).await;
                }
                Cmd::PhotoSync { state, photos_dir, dir, include_albums, confirmed, cancel } => {
                    handle_photo_sync(&connected, &event_tx, &state, &photos_dir, dir, include_albums, &confirmed, &cancel).await;
                }
                Cmd::PhotoPush { state, files } => {
                    handle_photo_push(&connected, &event_tx, &state, &files).await;
                }
                Cmd::PhotoPushAlbum { state, files, target } => {
                    handle_photo_push_album(&connected, &event_tx, &state, &files, target).await;
                }
                Cmd::Pull { remote, local } => {
                    handle_pull(&connected, &event_tx, &remote, &local).await;
                }
                Cmd::Push { local, remote_dir } => {
                    handle_push(&connected, &event_tx, &local, &remote_dir).await;
                }
                Cmd::Catalog => {
                    handle_catalog(&connected, &event_tx).await;
                }
                Cmd::Artwork {
                    album_sync_id,
                    path,
                } => {
                    handle_artwork(&connected, &event_tx, album_sync_id, &path).await;
                }
                Cmd::Export { sync_id, out_dir } => {
                    handle_export(&connected, &event_tx, sync_id, &out_dir).await;
                }
                Cmd::ImportMusic { source, state, host_name, udid, socket, direction, cancel, only, removals, exclude } => {
                    handle_import_music(&event_tx, &source, &state, &host_name, udid, socket, direction, cancel, only, removals, exclude).await;
                }
                Cmd::CheckDevice { state, trace, udid, socket } => {
                    handle_check_device(&event_tx, &state, &trace, udid, socket).await;
                }
                Cmd::PlanMusic { source, state, host_name: _, udid, socket, cancel, include } => {
                    handle_plan_music(&event_tx, &source, &state, udid, socket, cancel, include).await;
                }
                Cmd::ContactsImportThunderbird { state, book, mode } => {
                    handle_contacts_import(&event_tx, &state, &book, mode);
                }
                Cmd::ContactsSyncToThunderbird { state, book } => {
                    handle_contacts_sync_to_thunderbird(&event_tx, &state, &book);
                }
                Cmd::ContactsPreview { state, book, read_phone, udid } => {
                    handle_contacts_preview(&event_tx, &state, book.as_deref(), read_phone, udid.as_deref()).await;
                }
                Cmd::ContactsImportPhone { state, udid, mode, cancel } => {
                    handle_contacts_import_phone(&event_tx, &state, udid.as_deref(), mode, cancel.as_deref()).await;
                }
                Cmd::ContactsPushPhone { state, contacts, deleted, udid, cancel } => {
                    handle_contacts_push_phone(&event_tx, &state, &contacts, &deleted, udid.as_deref(), cancel.as_deref()).await;
                }
                Cmd::VideoPlay { local_path, ffmpeg } => {
                    if let Some(old) = video.take() {
                        stop_video_session(old);
                    }
                    match start_video_session(&local_path, &ffmpeg, 0.0, &event_tx) {
                        Ok(sess) => video = Some(sess),
                        Err(e) => {
                            event_tx
                                .send(Event::Message(format!("video playback failed: {e:#}")))
                                .ok();
                        }
                    }
                }
                Cmd::VideoPause => {
                    if let Some(sess) = &video {
                        sess.paused.store(true, Ordering::Relaxed);
                    }
                }
                Cmd::VideoResume => {
                    if let Some(sess) = &video {
                        sess.paused.store(false, Ordering::Relaxed);
                    }
                }
                Cmd::VideoStop => {
                    if let Some(old) = video.take() {
                        stop_video_session(old);
                    }
                }
                Cmd::VideoSeek { seconds } => {
                    if let Some(old) = video.take() {
                        let (path, ffmpeg) = (old.path.clone(), old.ffmpeg.clone());
                        stop_video_session(old);
                        match start_video_session(&path, &ffmpeg, seconds, &event_tx) {
                            Ok(sess) => video = Some(sess),
                            Err(e) => {
                                event_tx
                                    .send(Event::Message(format!("video seek failed: {e:#}")))
                                    .ok();
                            }
                        }
                    }
                }
                Cmd::Quit => {
                    if let Some(old) = video.take() {
                        stop_video_session(old);
                    }
                    break;
                }
            }
        }
    });
}

fn pick_wanted_device<'a>(
    devices: &'a [ios_core::DeviceInfo],
    wanted_udid: &str,
) -> Option<&'a ios_core::DeviceInfo> {
    devices
        .iter()
        .find(|d| d.udid == wanted_udid)
        .or_else(|| {
            if wanted_udid.trim().is_empty() && devices.len() == 1 {
                devices.first()
            } else {
                None
            }
        })
}

/// Idle presence check (3s cadence via recv_timeout): emit
/// Online(None) once when the connected device vanishes, and
/// auto-connect when a wanted device appears.
async fn poll_presence(
    connected: &mut Option<ConnectedDevice>,
    event_tx: &EventSender,
    wanted_udid: &str,
    online_emitted: &mut bool,
    list_err_streak: &mut u32,
) {
    let devices = match ios_core::list_devices().await {
        Ok(d) => {
            *list_err_streak = 0;
            d
        }
        Err(_) => {
            // usbmuxd unreachable (e.g. restarted on replug): its
            // restart kills existing sessions, so after a couple of
            // consecutive failures drop the (dead) connection and
            // let the next successful poll reconnect fresh.
            if connected.is_some() {
                *list_err_streak += 1;
                if *list_err_streak >= 2 {
                    *connected = None;
                    *online_emitted = false;
                    *list_err_streak = 0;
                    event_tx.send(Event::Online(None)).ok();
                }
            }
            return;
        }
    };
    if let Some(conn) = connected.as_ref() {
        let still = devices.iter().any(|d| d.udid == conn.info.udid);
        if !still {
            *connected = None;
            *online_emitted = false;
            event_tx.send(Event::Online(None)).ok();
        }
        return;
    }
    if pick_wanted_device(&devices, wanted_udid).is_some() {
        handle_connect(connected, event_tx, wanted_udid).await;
        *online_emitted = connected.is_some();
    } else if *online_emitted {
        *online_emitted = false;
        event_tx.send(Event::Online(None)).ok();
    }
}

async fn handle_connect(
    connected: &mut Option<ConnectedDevice>,
    event_tx: &EventSender,
    udid: &str,
) {
    let devices = match ios_core::list_devices().await {
        Ok(d) => d,
        Err(e) => {
            event_tx.send(Event::Message(format!("list devices: {e}"))).ok();
            return;
        }
    };
    let hit = if let Some(d) = devices.iter().find(|d| d.udid == udid) {
        Some(d.clone())
    } else if udid.trim().is_empty() && devices.len() == 1 {
        devices.first().cloned()
    } else {
        None
    };
    let Some(dev) = hit else {
        event_tx.send(Event::Message("device not listed".into())).ok();
        return;
    };
    match ios_core::connect(
        &dev.udid,
        ios_core::ConnectOptions {
            pair_record_path: None,
            skip_tunnel: true,
            ..Default::default()
        },
    )
    .await
    {
        Ok(conn) => {
            let card = device_card(&conn).await;
            *connected = Some(conn);
            event_tx.send(Event::Online(Some(card))).ok();
            event_tx.send(Event::Message(format!("connected {}", dev.udid))).ok();
        }
        Err(e) => {
            event_tx.send(Event::Message(format!("connect failed: {e}"))).ok();
        }
    }
}

/// Build the rail-card identity from lockdown: user device name, marketing
/// model (mapped from ProductType when known), and iOS version.
async fn device_card(conn: &ConnectedDevice) -> DeviceCard {
    let ios = conn
        .product_version()
        .await
        .ok()
        .map(|v| v.to_string());
    let device_name = match conn.lockdown_get_value(Some("DeviceName")).await {
        Ok(v) => v.as_string().map(|s| s.to_string()),
        Err(_) => None,
    };
    let product_type = match conn.lockdown_get_value(Some("ProductType")).await {
        Ok(v) => v.as_string().map(|s| s.to_string()),
        Err(_) => None,
    };
    let marketed = product_type.as_deref().and_then(marketing_name);
    let name = match (device_name.as_deref(), marketed) {
        (Some(n), _) if !n.is_empty() && n != "iPhone" => n.to_string(),
        (_, Some(m)) => m.to_string(),
        (Some(n), None) if !n.is_empty() => n.to_string(),
        _ => "iPhone".to_string(),
    };
    DeviceCard {
        name,
        ios,
        udid: conn.info.udid.clone(),
    }
}

/// Common ProductType -> marketing name. Unknown types fall back to the
/// lockdown DeviceName, so this only needs recent models.
fn marketing_name(pt: &str) -> Option<&'static str> {
    Some(match pt {
        "iPhone10,3" | "iPhone10,6" => "iPhone X",
        "iPhone11,8" => "iPhone XR",
        "iPhone11,2" => "iPhone XS",
        "iPhone11,4" | "iPhone11,6" => "iPhone XS Max",
        "iPhone12,1" => "iPhone 11",
        "iPhone12,3" => "iPhone 11 Pro",
        "iPhone12,5" => "iPhone 11 Pro Max",
        "iPhone13,1" => "iPhone 12 mini",
        "iPhone13,2" => "iPhone 12",
        "iPhone13,3" => "iPhone 12 Pro",
        "iPhone13,4" => "iPhone 12 Pro Max",
        "iPhone14,4" => "iPhone 13 mini",
        "iPhone14,5" => "iPhone 13",
        "iPhone14,2" => "iPhone 13 Pro",
        "iPhone14,3" => "iPhone 13 Pro Max",
        "iPhone14,7" => "iPhone 14",
        "iPhone14,8" => "iPhone 14 Plus",
        "iPhone15,2" => "iPhone 14 Pro",
        "iPhone15,3" => "iPhone 14 Pro Max",
        "iPhone15,4" => "iPhone 15",
        "iPhone15,5" => "iPhone 15 Plus",
        "iPhone16,1" => "iPhone 15 Pro",
        "iPhone16,2" => "iPhone 15 Pro Max",
        "iPhone17,3" => "iPhone 16",
        "iPhone17,4" => "iPhone 16 Plus",
        "iPhone17,1" => "iPhone 16 Pro",
        "iPhone17,2" => "iPhone 16 Pro Max",
        "iPhone18,3" => "iPhone 17",
        "iPhone18,1" => "iPhone 17 Pro",
        "iPhone18,2" => "iPhone 17 Pro Max",
        _ => return None,
    })
}

async fn handle_navigate(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    path: &str,
) {
    let Some(conn) = connected.as_ref() else {
        event_tx.send(Event::Message("not connected".into())).ok();
        return;
    };
    match afc::list_dir_flat(conn, path).await {
        Ok(entries) => {
            event_tx.send(Event::Entries(entries)).ok();
        }
        Err(e) => {
            event_tx.send(Event::Message(format!("scan {path}: {e}"))).ok();
        }
    }
}

async fn handle_pull(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    remote: &str,
    local: &PathBuf,
) {
    let Some(conn) = connected.as_ref() else {
        event_tx.send(Event::Message("not connected".into())).ok();
        return;
    };
    match pull_file_to(conn, remote, local).await {
        Ok(msg) => {
            event_tx.send(Event::Message(msg)).ok();
        }
        Err(e) => {
            event_tx.send(Event::Message(format!("pull {remote}: {e}"))).ok();
        }
    }
}

/// List a single device directory (no recursion) for the Photos grid.
/// Merged Library listing: every DCIM bucket (except Apple's .MISC
/// staging folder), newest first by file mtime. `.AAE` editing
/// sidecars are not photos and are left out.
async fn list_all_dc(
    conn: &ios_core::ConnectedDevice,
) -> afc::AfcResult<Vec<crate::afc::FsEntry>> {
    let root = afc::list_dir_flat(conn, "/DCIM").await?;
    let mut all = Vec::new();
    for d in root.iter().filter(|e| e.is_dir && e.name != ".MISC") {
        let mut sub = afc::list_dir_flat(conn, &d.full_path).await?;
        all.append(&mut sub);
    }
    all.retain(|e| !e.is_dir && !e.name.to_lowercase().ends_with(".aae"));
    all.sort_by(|a, b| {
        b.mtime_ns
            .cmp(&a.mtime_ns)
            .then_with(|| b.name.cmp(&a.name))
    });
    Ok(all)
}

async fn handle_list_photos(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    path: &str,
) {
    let Some(conn) = connected.as_ref() else {
        event_tx.send(Event::Message("not connected".into())).ok();
        return;
    };
    let result = if path == crate::gui::PHOTOS_ALL {
        list_all_dc(conn).await
    } else {
        afc::list_dir_flat(conn, path).await
    };
    match result {
        Ok(entries) => {
            event_tx
                .send(Event::Photos {
                    path: path.to_string(),
                    entries,
                })
                .ok();
        }
        Err(e) => {
            event_tx
                .send(Event::Message(format!("list {path}: {e}")))
                .ok();
        }
    }
}

/// Pull the cached JPEG preview for one photo. Silent when the cache has no
/// entry (the grid keeps its placeholder tile).
async fn handle_photo_thumb(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    photo_path: &str,
) {
    let Some(conn) = connected.as_ref() else {
        return;
    };
    if let Ok(Some(bytes)) = afc::pull_photo_thumbnail(conn, photo_path).await {
        event_tx
            .send(Event::PhotoThumb {
                photo_path: photo_path.to_string(),
                bytes,
            })
            .ok();
    }
}

/// Pull one original photo file for the viewer (decode may fail for
/// HEIC; the GUI then falls back to the cached JPEG preview).
async fn handle_photo_full(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    photo_path: &str,
) {
    let Some(conn) = connected.as_ref() else {
        return;
    };
    let Ok(mut af) = afc::open_conn(conn).await else {
        return;
    };
    if let Ok(bytes) = afc::pull_file(&mut af, photo_path).await {
        event_tx
            .send(Event::PhotoFull {
                photo_path: photo_path.to_string(),
                bytes,
            })
            .ok();
    }
}

async fn handle_photo_albums_list(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    state: &std::path::Path,
    force: bool,
) {
    if !force {
        if let Some(list) = crate::photosync::load_cached_albums(state) {
            let n = list.len();
            event_tx.send(Event::PhotoAlbums(list)).ok();
            event_tx
                .send(Event::Message(format!("{n} phone albums")))
                .ok();
            return;
        }
    }
    let Some(conn) = connected.as_ref() else {
        event_tx.send(Event::Message("not connected".into())).ok();
        return;
    };
    match crate::photosync::list_albums(conn, state).await {
        Ok(list) => {
            let n = list.len();
            event_tx.send(Event::PhotoAlbums(list)).ok();
            event_tx
                .send(Event::Message(format!("{n} phone albums")))
                .ok();
        }
        Err(e) => {
            let msg = format!("photo albums failed: {e:#}");
            event_tx.send(Event::PhotoOpDone(msg.clone())).ok();
            event_tx.send(Event::Message(msg)).ok();
        }
    }
}

fn empty_sync_plan() -> PhotoSyncPlanSummary {
    PhotoSyncPlanSummary {
        pull: 0,
        push: 0,
        album_pull: 0,
        album_push: 0,
        album_link: 0,
        skipped_existing: 0,
        skipped_nonpushable: 0,
        pull_samples: Vec::new(),
        push_samples: Vec::new(),
        probable: Vec::new(),
    }
}

async fn handle_photo_sync_plan(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    state: &std::path::Path,
    photos_dir: &std::path::Path,
    dir: settings::SyncDirection,
    include_albums: bool,
) {
    let Some(conn) = connected.as_ref() else {
        event_tx.send(Event::Message("not connected".into())).ok();
        event_tx.send(Event::PhotoSyncPlanReady(empty_sync_plan())).ok();
        return;
    };
    let dir = match dir {
        settings::SyncDirection::PhoneToLocal => crate::photosync::PhotoSyncDirection::PhoneToLocal,
        settings::SyncDirection::LocalToPhone => crate::photosync::PhotoSyncDirection::LocalToPhone,
        settings::SyncDirection::TwoWay => crate::photosync::PhotoSyncDirection::TwoWay,
    };
    match crate::photosync::plan_sync(conn, state, photos_dir, dir, include_albums).await {
        Ok(plan) => {
            let summary = PhotoSyncPlanSummary {
                pull: plan.pull.len(),
                push: plan.push.len(),
                album_pull: plan.album_pull.len(),
                album_push: plan.album_push.iter().map(|(_, f)| f.len()).sum(),
                album_link: plan.album_link.iter().map(|(_, f)| f.len()).sum(),
                skipped_existing: plan.skipped_existing,
                skipped_nonpushable: plan.skipped_nonpushable,
                pull_samples: plan
                    .pull
                    .iter()
                    .take(6)
                    .map(|(r, _)| r.rsplit('/').next().unwrap_or(r).to_string())
                    .collect(),
                push_samples: plan
                    .push
                    .iter()
                    .take(6)
                    .map(|p| {
                        p.file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default()
                    })
                    .collect(),
                probable: plan
                    .probable
                    .iter()
                    .map(|m| ProbableSummary {
                        local: m.local.clone(),
                        local_name: m.local_name.clone(),
                        phone_remote: m.phone_remote.clone(),
                        phone_name: m.phone_name.clone(),
                        reason: m.reason.clone(),
                        ambiguous: m.ambiguous,
                    })
                    .collect(),
            };
            event_tx.send(Event::PhotoSyncPlanReady(summary)).ok();
        }
        Err(e) => {
            event_tx
                .send(Event::Message(format!("sync plan failed: {e:#}")))
                .ok();
            event_tx.send(Event::PhotoSyncPlanReady(empty_sync_plan())).ok();
        }
    }
}

async fn handle_photo_sync(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    state: &std::path::Path,
    photos_dir: &std::path::Path,
    dir: settings::SyncDirection,
    include_albums: bool,
    confirmed: &[(PathBuf, String)],
    cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    let Some(conn) = connected.as_ref() else {
        let msg = "sync failed: not connected".to_string();
        event_tx.send(Event::PhotoOpDone(msg.clone())).ok();
        event_tx.send(Event::Message(msg)).ok();
        return;
    };
    let tx = event_tx.clone();
    let progress = move |m: String| {
        tx.send(Event::Message(m)).ok();
    };
    let dir = match dir {
        settings::SyncDirection::PhoneToLocal => crate::photosync::PhotoSyncDirection::PhoneToLocal,
        settings::SyncDirection::LocalToPhone => crate::photosync::PhotoSyncDirection::LocalToPhone,
        settings::SyncDirection::TwoWay => crate::photosync::PhotoSyncDirection::TwoWay,
    };
    match crate::photosync::sync_photos(conn, state, photos_dir, dir, include_albums, confirmed, cancel, &progress).await {
        Ok(msg) => {
            event_tx.send(Event::PhotoOpDone(msg.clone())).ok();
            event_tx.send(Event::Message(msg)).ok();
            event_tx.send(Event::PhotoDeleteDone).ok();
        }
        Err(e) => {
            let msg = format!("sync failed: {e:#}");
            event_tx.send(Event::PhotoOpDone(msg.clone())).ok();
            event_tx.send(Event::Message(msg)).ok();
        }
    }
}

async fn handle_photo_delete(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    state: &std::path::Path,
    paths: &[String],
) {
    let Some(conn) = connected.as_ref() else {
        event_tx.send(Event::Message("not connected".into())).ok();
        return;
    };
    let tx = event_tx.clone();
    let progress = move |m: String| {
        tx.send(Event::Message(m)).ok();
    };
    match crate::photosync::delete_phone_photos(conn, state, paths, &progress).await {
        Ok(msg) => {
            event_tx.send(Event::PhotoOpDone(msg.clone())).ok();
            event_tx.send(Event::Message(msg)).ok();
            event_tx.send(Event::PhotoDeleteDone).ok();
        }
        Err(e) => {
            let msg = format!("delete failed: {e:#}");
            event_tx.send(Event::PhotoOpDone(msg.clone())).ok();
            event_tx.send(Event::Message(msg)).ok();
        }
    }
}

async fn handle_photo_album_mutate(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    state: &std::path::Path,
    mutation: crate::photosync::AlbumMutation,
) {
    let Some(conn) = connected.as_ref() else {
        event_tx.send(Event::Message("not connected".into())).ok();
        return;
    };
    let tx = event_tx.clone();
    let progress = move |m: String| {
        tx.send(Event::Message(m)).ok();
    };
    match crate::photosync::mutate_album(conn, state, mutation, &progress).await {
        Ok((msg, albums)) => {
            event_tx.send(Event::PhotoAlbums(albums)).ok();
            event_tx.send(Event::PhotoOpDone(msg.clone())).ok();
            event_tx.send(Event::Message(msg)).ok();
        }
        Err(e) => {
            let msg = format!("album change failed: {e:#}");
            event_tx.send(Event::PhotoOpDone(msg.clone())).ok();
            event_tx.send(Event::Message(msg)).ok();
        }
    }
}

async fn handle_photo_push(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    state: &std::path::Path,
    files: &[PathBuf],
) {
    let Some(conn) = connected.as_ref() else {
        event_tx.send(Event::Message("not connected".into())).ok();
        return;
    };
    let tx = event_tx.clone();
    let progress = move |m: String| {
        tx.send(Event::Message(m)).ok();
    };
    match crate::photosync::push_photos(conn, state, files, &progress).await {
        Ok(paths) => {
            let msg = format!(
                "pushed {} photo(s) into the phone library — force-quit and reopen Photos on the phone to update",
                paths.len()
            );
            event_tx.send(Event::PhotoOpDone(msg.clone())).ok();
            event_tx.send(Event::Message(msg)).ok();
            if let Ok(list) = crate::photosync::list_albums(conn, state).await {
                event_tx.send(Event::PhotoAlbums(list)).ok();
            }
        }
        Err(e) => {
            let msg = format!("photo push failed: {e:#}");
            event_tx.send(Event::PhotoOpDone(msg.clone())).ok();
            event_tx.send(Event::Message(msg)).ok();
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_photo_push_album(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    state: &std::path::Path,
    files: &[PathBuf],
    target: crate::photosync::AlbumTarget,
) {
    let Some(conn) = connected.as_ref() else {
        event_tx.send(Event::Message("not connected".into())).ok();
        return;
    };
    let tx = event_tx.clone();
    let progress = move |m: String| {
        tx.send(Event::Message(m)).ok();
    };
    match crate::photosync::push_and_add_to_album(conn, state, files, &target, &progress).await {
        Ok(msg) => {
            event_tx.send(Event::PhotoOpDone(msg.clone())).ok();
            event_tx.send(Event::Message(msg)).ok();
            if let Ok(list) = crate::photosync::list_albums(conn, state).await {
                event_tx.send(Event::PhotoAlbums(list)).ok();
            }
        }
        Err(e) => {
            let msg = format!("photo push failed: {e:#}");
            event_tx.send(Event::PhotoOpDone(msg.clone())).ok();
            event_tx.send(Event::Message(msg)).ok();
        }
    }
}

struct VideoSession {
    child: std::process::Child,
    audio_child: Option<std::process::Child>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
    audio_handle: Option<std::thread::JoinHandle<()>>,
    path: PathBuf,
    ffmpeg: String,
}

fn stop_video_session(mut sess: VideoSession) {
    sess.stop.store(true, Ordering::Relaxed);
    let _ = sess.child.kill();
    if let Some(a) = sess.audio_child.as_mut() {
        let _ = a.kill();
    }
    let _ = sess.child.wait();
    if let Some(a) = sess.audio_child.as_mut() {
        let _ = a.wait();
    }
    if let Some(h) = sess.handle.take() {
        let _ = h.join();
    }
    if let Some(h) = sess.audio_handle.take() {
        let _ = h.join();
    }
}

fn parse_rate(s: &str) -> f64 {
    match s.split_once('/') {
        Some((n, d)) => {
            let n: f64 = n.trim().parse().unwrap_or(0.0);
            let d: f64 = d.trim().parse().unwrap_or(0.0);
            if d > 0.0 { n / d } else { 0.0 }
        }
        None => s.trim().parse().unwrap_or(0.0),
    }
}

fn ffprobe_path(ffmpeg: &str) -> String {
    if ffmpeg == "ffmpeg" {
        "ffprobe".to_string()
    } else {
        ffmpeg.replace("ffmpeg", "ffprobe")
    }
}

/// Start an ffmpeg decode session: raw RGB frames at 640px wide,
/// pumped by a reader thread throttled to the source frame rate.
fn start_video_session(
    path: &std::path::Path,
    ffmpeg: &str,
    offset: f64,
    event_tx: &EventSender,
) -> anyhow::Result<VideoSession> {
    let probe = std::process::Command::new(ffprobe_path(ffmpeg))
        .args(["-v", "error", "-show_entries", "stream=codec_type,width,height,avg_frame_rate", "-show_entries", "format=duration", "-of", "json"])
        .arg(path)
        .output()?;
    let v: serde_json::Value = serde_json::from_slice(&probe.stdout)?;
    let stream = &v["streams"][0];
    let (w, h) = (
        stream["width"].as_u64().unwrap_or(640),
        stream["height"].as_u64().unwrap_or(360),
    );
    let fps = parse_rate(stream["avg_frame_rate"].as_str().unwrap_or("30/1"));
    let duration = v["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    let has_audio = v["streams"]
        .as_array()
        .map(|arr| arr.iter().any(|st| st["codec_type"] == "audio"))
        .unwrap_or(false);
    let scaled_h = (((640 * h) / w.max(1)) & !1).max(2) as u32;

    let mut cmd = std::process::Command::new(ffmpeg);
    cmd.args(["-v", "error"]);
    if offset > 0.0 {
        cmd.args(["-ss", &format!("{offset:.3}")]);
    }
    cmd.arg("-i")
        .arg(path)
        .args(["-vf", &format!("scale=640:{scaled_h}"), "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = cmd.spawn()?;
    let mut stdout = child.stdout.take().expect("piped stdout");

    event_tx
        .send(Event::VideoInfo {
            duration,
            fps: if fps > 0.0 { fps } else { 30.0 },
        })
        .ok();

    let stop = Arc::new(AtomicBool::new(false));
    let paused = Arc::new(AtomicBool::new(false));
    let (stop2, paused2, tx2) = (stop.clone(), paused.clone(), event_tx.clone());
    let frame_bytes = (640usize * scaled_h as usize) * 3;
    let interval = Duration::from_secs_f64(1.0 / if fps > 0.0 { fps } else { 30.0 });
    let handle = std::thread::spawn(move || {
        let mut idx = 0u64;
        let mut next = std::time::Instant::now();
        loop {
            if stop2.load(Ordering::Relaxed) {
                return;
            }
            if paused2.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(40));
                next = std::time::Instant::now();
                continue;
            }
            let mut buf = vec![0u8; frame_bytes];
            match stdout.read_exact(&mut buf) {
                Ok(()) => {}
                Err(_) => {
                    let _ = tx2.send(Event::VideoEnded);
                    return;
                }
            }
            let _ = tx2.send(Event::VideoFrame {
                width: 640,
                height: scaled_h,
                bytes: buf,
                index: idx,
            });
            idx += 1;
            next += interval;
            let now = std::time::Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            } else {
                next = now;
            }
        }
    });

    // Audio: second ffmpeg process decoding to paced s16le PCM.
    let (audio_child, audio_handle) = if has_audio {
        let mut acmd = std::process::Command::new(ffmpeg);
        acmd.args(["-v", "error"]);
        if offset > 0.0 {
            acmd.args(["-ss", &format!("{offset:.3}")]);
        }
        acmd.arg("-i")
            .arg(path)
            .args([
                "-vn",
                "-ac",
                &AUDIO_CHANNELS.to_string(),
                "-ar",
                &AUDIO_RATE.to_string(),
                "-f",
                "s16le",
                "pipe:1",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        match acmd.spawn() {
            Ok(mut achild) => {
                let mut aout = achild.stdout.take().expect("piped stdout");
                let (stop2, paused2, tx2) = (stop.clone(), paused.clone(), event_tx.clone());
                let chunk_dur = Duration::from_secs_f64(
                    8192.0 / (AUDIO_RATE as f64 * AUDIO_CHANNELS as f64 * 2.0),
                );
                let ahandle = std::thread::spawn(move || {
                    let mut next = std::time::Instant::now();
                    loop {
                        if stop2.load(Ordering::Relaxed) {
                            return;
                        }
                        if paused2.load(Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_millis(40));
                            next = std::time::Instant::now();
                            continue;
                        }
                        let mut buf = vec![0u8; 8192];
                        match aout.read_exact(&mut buf) {
                            Ok(()) => {
                                let _ = tx2.send(Event::VideoAudio { bytes: buf });
                            }
                            Err(_) => {
                                let _ = tx2.send(Event::VideoAudioEnded);
                                return;
                            }
                        }
                        next += chunk_dur;
                        let now = std::time::Instant::now();
                        if next > now {
                            std::thread::sleep(next - now);
                        } else {
                            next = now;
                        }
                    }
                });
                (Some(achild), Some(ahandle))
            }
            Err(_) => (None, None),
        }
    } else {
        (None, None)
    };

    Ok(VideoSession {
        child,
        audio_child,
        stop,
        paused,
        handle: Some(handle),
        audio_handle,
        path: path.to_path_buf(),
        ffmpeg: ffmpeg.to_string(),
    })
}

async fn handle_music_playlists_push(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    state: &std::path::Path,
    playlists: &[(String, Vec<u64>)],
) {
    let Some(conn) = connected.as_ref() else {
        event_tx.send(Event::Message("not connected".into())).ok();
        return;
    };
    let tx = event_tx.clone();
    match crate::musicplaylists::push_playlists(conn, state, playlists, &|line| {
        let _ = tx.send(Event::Message(line));
    })
    .await
    {
        Ok(msg) => {
            event_tx.send(Event::MusicPlaylistsDone(msg)).ok();
        }
        Err(e) => {
            event_tx
                .send(Event::Message(format!("playlist push failed: {e:#}")))
                .ok();
        }
    }
}

async fn handle_music_preview(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    remote: &str,
    local: &std::path::Path,
) {
    let Some(conn) = connected.as_ref() else {
        event_tx.send(Event::Message("not connected".into())).ok();
        return;
    };
    match crate::afc::download_file_to(conn, remote, local).await {
        Ok(()) => {
            event_tx
                .send(Event::MusicPreviewReady {
                    local_path: local.to_path_buf(),
                })
                .ok();
        }
        Err(e) => {
            event_tx
                .send(Event::Message(format!("preview download failed: {e:#}")))
                .ok();
        }
    }
}

async fn handle_photo_play(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    state: &std::path::Path,
    photo_path: &str,
) {
    let Some(conn) = connected.as_ref() else {
        event_tx.send(Event::Message("not connected".into())).ok();
        return;
    };
    let name = photo_path.rsplit('/').next().unwrap_or("video");
    let local = state
        .join("photos-work")
        .join("video-cache")
        .join(name);
    event_tx
        .send(Event::Message(format!("downloading {name} for playback…")))
        .ok();
    match crate::afc::download_file_to(conn, photo_path, &local).await {
        Ok(()) => {
            event_tx.send(Event::PhotoPlayReady { local_path: local }).ok();
        }
        Err(e) => {
            event_tx
                .send(Event::Message(format!("video download failed: {e:#}")))
                .ok();
        }
    }
}

async fn pull_file_to(
    conn: &ConnectedDevice,
    remote: &str,
    local: &PathBuf,
) -> anyhow::Result<String> {
    let mut af = afc::open_conn(conn).await?;
    let bytes = afc::pull_file(&mut af, remote).await?;
    // A target with no extension is treated as a directory (the GUI passes
    // folders like ~/Pictures/iPhoneMagic-import) and created on demand.
    let as_dir = local.is_dir() || (local.extension().is_none() && local.file_name().is_some());
    let local_path = if as_dir {
        if !local.exists() {
            std::fs::create_dir_all(local)?;
        }
        local.join(remote.rsplit('/').next().unwrap_or("file"))
    } else {
        local.clone()
    };
    std::fs::write(&local_path, &bytes)?;
    Ok(format!("saved {} bytes -> {:?}", bytes.len(), local_path))
}

async fn handle_push(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    local: &PathBuf,
    remote_dir: &str,
) {
    let Some(conn) = connected.as_ref() else {
        event_tx.send(Event::Message("not connected".into())).ok();
        return;
    };
    match afc::open_conn(conn).await {
        Ok(mut af) => {
            let file_name = local
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("upload");
            let remote_path = format!("{}/{}", remote_dir.trim_end_matches('/'), file_name);
            match afc::push_file(&mut af, local, &remote_path).await {
                Ok(()) => {
                    event_tx
                        .send(Event::Message(format!("uploaded to {remote_path}")))
                        .ok();
                }
                Err(e) => {
                    event_tx.send(Event::Message(format!("push: {e}"))).ok();
                }
            }
        }
        Err(e) => {
            event_tx.send(Event::Message(format!("afc open: {e}"))).ok();
        }
    }
}

fn handle_contacts_import(
    event_tx: &EventSender,
    state: &Path,
    book: &Path,
    mode: crate::contacts::MergeMode,
) {
    match crate::contacts::import_thunderbird(state, book, mode) {
        Ok((contacts, imported)) => {
            event_tx
                .send(Event::Message(format!(
                    "merged {imported} contact(s) from {} ({} in workspace)",
                    book.display(),
                    contacts.len()
                )))
                .ok();
            event_tx.send(Event::ContactsLoaded(contacts)).ok();
        }
        Err(e) => {
            event_tx
                .send(Event::Message(format!("Thunderbird import failed: {e:#}")))
                .ok();
        }
    }
}

fn handle_contacts_sync_to_thunderbird(event_tx: &EventSender, state: &Path, book: &Path) {
    match crate::contacts::sync_to_thunderbird(state, book) {
        Ok((contacts, written, backup)) => {
            event_tx
                .send(Event::Message(format!(
                    "synced {written} contact(s) to Thunderbird book {} (backup: {})",
                    book.display(),
                    backup.display()
                )))
                .ok();
            event_tx.send(Event::ContactsLoaded(contacts)).ok();
        }
        Err(e) => {
            event_tx
                .send(Event::Message(format!("sync to Thunderbird failed: {e:#}")))
                .ok();
        }
    }
}

async fn handle_contacts_preview(
    event_tx: &EventSender,
    state: &Path,
    book: Option<&Path>,
    read_phone: bool,
    udid: Option<&str>,
) {
    let mut errors: Vec<String> = Vec::new();
    let tb = match book {
        Some(book) => match crate::contacts::read_thunderbird_book(book) {
            Ok(v) => v,
            Err(e) => {
                errors.push(format!("Thunderbird: {e:#}"));
                Vec::new()
            }
        },
        None => Vec::new(),
    };
    let phone = if read_phone {
        match crate::mobilesync::read_phone_contacts(state, udid, None).await {
            Ok(v) => v,
            Err(e) => {
                errors.push(format!("iPhone: {e:#}"));
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };
    let error = (!errors.is_empty()).then(|| errors.join(" · "));
    event_tx.send(Event::ContactsPreview { tb, phone, error }).ok();
}

async fn handle_contacts_import_phone(
    event_tx: &EventSender,
    state: &Path,
    udid: Option<&str>,
    mode: crate::contacts::MergeMode,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) {
    let result = async {
        let phone = crate::mobilesync::read_phone_contacts(state, udid, cancel).await?;
        let imported = phone.len();
        let existing = crate::contacts::load_workspace(state)?;
        let merged = crate::contacts::merge_contacts_mode(existing, phone, mode);
        crate::contacts::save_workspace(state, &merged)?;
        Ok::<(Vec<crate::contacts::Contact>, usize), anyhow::Error>((merged, imported))
    }
    .await;
    match result {
        Ok((contacts, imported)) => {
            let hint = if imported == 0 {
                " (0 returned — iCloud Contacts may be the active source; USB sync cannot read iCloud-only contacts)"
            } else {
                ""
            };
            event_tx
                .send(Event::Message(format!(
                    "merged {imported} contact(s) from iPhone ({} in workspace){hint}",
                    contacts.len()
                )))
                .ok();
            event_tx.send(Event::ContactsLoaded(contacts)).ok();
        }
        Err(e) => {
            event_tx
                .send(Event::Message(format!("iPhone contacts import failed: {e:#}")))
                .ok();
        }
    }
}

async fn handle_contacts_push_phone(
    event_tx: &EventSender,
    state: &Path,
    contacts: &[crate::contacts::Contact],
    deleted: &[i64],
    udid: Option<&str>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) {
    let added = contacts.iter().filter(|c| c.device_id.is_none()).count();
    let updated = contacts
        .iter()
        .filter(|c| c.device_id.is_some_and(|d| !deleted.contains(&d)))
        .count();
    let result = crate::mobilesync::push_workspace_contacts(state, contacts, deleted, udid, cancel).await;
    match result {
        Ok(assigned) => {
            // Bind newly assigned device ids back into the workspace.
            let mut workspace = crate::contacts::load_workspace(state).unwrap_or_default();
            for c in &mut workspace {
                if let Some((_, dev)) = assigned.iter().find(|(wid, _)| *wid == c.id) {
                    c.device_id = Some(*dev);
                }
            }
            if let Err(e) = crate::contacts::save_workspace(state, &workspace) {
                event_tx
                    .send(Event::Message(format!("pushed, but saving workspace failed: {e:#}")))
                    .ok();
            }
            event_tx
                .send(Event::Message(format!(
                    "pushed to iPhone: {added} added ({} assigned ids), {updated} updated, {} deleted",
                    assigned.len(),
                    deleted.len()
                )))
                .ok();
            event_tx.send(Event::ContactsLoaded(workspace)).ok();
        }
        Err(e) => {
            event_tx
                .send(Event::Message(format!("iPhone contacts push failed: {e:#}")))
                .ok();
        }
    }
}

async fn handle_catalog(connected: &Option<ConnectedDevice>, event_tx: &EventSender) {
    let Some(conn) = connected.as_ref() else {
        event_tx.send(Event::Message("not connected".into())).ok();
        return;
    };
    event_tx
        .send(Event::Message("staging + normalizing library…".into()))
        .ok();
    let res = match afc::open_conn(conn).await {
        Ok(mut af) => {
            let stage = crate::gui::stage_dir();
            catalog::load_catalog_json(&mut af, &stage).await
        }
        Err(e) => Err(anyhow::anyhow!("afc open: {e}")),
    };
    match res {
        Ok(cat) => {
            let n = cat.tracks.len();
            event_tx.send(Event::CatalogLoaded(cat)).ok();
            event_tx
                .send(Event::Message(format!("library loaded: {n} tracks")))
                .ok();
        }
        Err(e) => {
            event_tx
                .send(Event::Message(format!("catalog failed: {e:#}")))
                .ok();
        }
    }
}

/// Pull one album cover on demand. The UI asks for covers as album cards
/// become visible, so the first paint never waits on the artwork cache.
async fn handle_artwork(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    album_sync_id: u64,
    path: &str,
) {
    let Some(conn) = connected.as_ref() else {
        return;
    };
    let Ok(mut af) = afc::open_conn(conn).await else {
        return;
    };
    if let Ok(bytes) = afc::pull_file(&mut af, path).await {
        event_tx
            .send(Event::Artwork {
                album_sync_id,
                bytes,
            })
            .ok();
    }
}

async fn handle_export(
    connected: &Option<ConnectedDevice>,
    event_tx: &EventSender,
    sync_id: u64,
    out_dir: &PathBuf,
) {
    let Some(conn) = connected.as_ref() else {
        event_tx.send(Event::Message("not connected".into())).ok();
        return;
    };
    let res = match afc::open_conn(conn).await {
        Ok(mut af) => {
            let stage = crate::gui::stage_dir();
            let scratch = stage.join("scratch");
            catalog::export_track_by_sync_id(&mut af, sync_id, &stage, out_dir, &scratch).await
        }
        Err(e) => Err(anyhow::anyhow!("afc open: {e}")),
    };
    match res {
        Ok(local) => {
            event_tx
                .send(Event::Exported(local.display().to_string()))
                .ok();
        }
        Err(e) => {
            event_tx
                .send(Event::Message(format!("export: {e:#}")))
                .ok();
        }
    }
}


/// Additive sync-engine ATC music sync from a local folder. NOT verified against
/// a device here; requires usbmuxd + current-schema synced phone + ffmpeg.
/// Build an engine whose events are forwarded as GUI progress; the
/// returned holds capture accumulates SyncBlocked reasons.
fn make_engine(
    event_tx: &EventSender,
    udid: Option<String>,
    socket: Option<std::ffi::OsString>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> anyhow::Result<(
    rustunes::engine::Engine,
    std::sync::Arc<std::sync::Mutex<Vec<String>>>,
)> {
    use rustunes::engine::{Config, DeviceConfig, Engine};
    let device = DeviceConfig::new(udid, socket)
        .map_err(|e| anyhow::anyhow!("device configuration: {e}"))?;
    let tx = std::sync::Arc::new(std::sync::Mutex::new(event_tx.clone()));
    let holds = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let holds_obs = holds.clone();
    let observer = move |ev: rustunes::engine::Event<'_>| -> anyhow::Result<()> {
        use rustunes::engine::Event as E;
        if let E::SyncBlocked(h) = &ev {
            let mut v = holds_obs.lock().unwrap();
            for hold in &h.holds {
                v.push(format!(
                    "{}: {}",
                    hold.path.as_deref().unwrap_or("journal"),
                    hold.reason
                ));
            }
        }
        if let Some(p) = map_progress(&ev) {
            tx.lock().unwrap().send(Event::MusicProgress(p)).ok();
        }
        Ok(())
    };
    Ok((
        Engine::new(
            Config {
                device,
                deadline: None,
                cancelled: cancel,
            },
            observer,
        ),
        holds,
    ))
}

/// Local -> phone sync-engine sync; returns the completion message.
#[allow(clippy::too_many_arguments)]
async fn do_local_sync(
    event_tx: &EventSender,
    source: &std::path::Path,
    state: &std::path::Path,
    host_name: &str,
    udid: Option<String>,
    socket: Option<std::ffi::OsString>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    only: Option<Vec<PathBuf>>, removals: Vec<u64>, exclude: Vec<PathBuf>,
) -> String {
    event_tx
        .send(Event::Message("music sync: local -> phone…".into()))
        .ok();
    let (engine, holds) = match make_engine(event_tx, udid.clone(), socket.clone(), cancel.clone()) {
        Ok(v) => v,
        Err(e) => return format!("music sync failed: {e}"),
    };
    let _ = engine;
    let holds_obs = holds.clone();
    let tx = std::sync::Arc::new(std::sync::Mutex::new(event_tx.clone()));
    let observer = move |ev: rustunes::engine::Event<'_>| -> anyhow::Result<()> {
        use rustunes::engine::Event as E;
        if let E::SyncBlocked(h) = &ev {
            let mut v = holds_obs.lock().unwrap();
            for hold in &h.holds {
                v.push(format!(
                    "{}: {}",
                    hold.path.as_deref().unwrap_or("journal"),
                    hold.reason
                ));
            }
        }
        if let Some(p) = map_progress(&ev) {
            tx.lock().unwrap().send(Event::MusicProgress(p)).ok();
        }
        Ok(())
    };
    match crate::musicmod::publish_music(
        source, state, host_name, udid, socket, cancel, observer, only.as_deref(), &removals, &exclude,
    )
    .await
    {
        Ok(result) => {
            let holds = holds.lock().unwrap().clone();
            sync_outcome_message(&result, &holds)
        }
        Err(e) => format!("music sync failed: {e:#}"),
    }
}

/// Phone -> local export via sync-engine pull with tracks_into: copies each
/// phone track no local file holds into the music folder and binds it in
/// the journal, so a following sync matches instead of re-adding.
#[allow(clippy::too_many_arguments)]
async fn do_pull_export(
    event_tx: &EventSender,
    source: &std::path::Path,
    state: &std::path::Path,
    udid: Option<String>,
    socket: Option<std::ffi::OsString>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<String, String> {
    event_tx
        .send(Event::Message("music sync: phone -> local…".into()))
        .ok();
    let (engine, _holds) = make_engine(event_tx, udid, socket, cancel)
        .map_err(|e| format!("music sync failed: {e}"))?;
    rustunes::engine::Engine::init_source_cache(state.join("source-cache"), true);
    let req = rustunes::engine::PullRequest {
        state,
        library: Some(source),
        recursive: true,
        dry_run: false,
        seconds: 300,
        tracks_into: Some(source),
    };
    match engine.pull(req).await {
        Ok(report) => Ok(format!(
            "export: {} copied · {} matched · {} unbound (no local file)",
            report.copied.len(),
            report.matched,
            report.unbound.len()
        )),
        Err(e) => Err(format!("music sync failed: {e:#}")),
    }
}

async fn handle_import_music(
    event_tx: &EventSender,
    source: &std::path::Path,
    state: &std::path::Path,
    host_name: &str,
    udid: Option<String>,
    socket: Option<std::ffi::OsString>,
    direction: settings::SyncDirection,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    only: Option<Vec<PathBuf>>, removals: Vec<u64>, exclude: Vec<PathBuf>,
) {
    match direction {
        settings::SyncDirection::LocalToPhone => {
            let msg = do_local_sync(event_tx, source, state, host_name, udid, socket, cancel, only, removals, exclude).await;
            event_tx.send(Event::MusicImportDone(msg)).ok();
        }
        settings::SyncDirection::PhoneToLocal => {
            let msg = match do_pull_export(event_tx, source, state, udid, socket, cancel).await {
                Ok(m) => m,
                Err(m) => m,
            };
            event_tx.send(Event::MusicImportDone(msg)).ok();
        }
        settings::SyncDirection::TwoWay => {
            match do_pull_export(event_tx, source, state, udid.clone(), socket.clone(), cancel.clone()).await {
                Ok(export_msg) => {
                    let sync_msg = do_local_sync(
                        event_tx, source, state, host_name, udid, socket, cancel, only, removals, exclude,
                    )
                    .await;
                    event_tx
                        .send(Event::MusicImportDone(format!("{export_msg} · {sync_msg}")))
                        .ok();
                }
                Err(m) => {
                    event_tx.send(Event::MusicImportDone(m)).ok();
                }
            }
        }
    }
}

/// Read-only device readiness (sync-engine `check_device`); phone_writes=0.
async fn handle_check_device(
    event_tx: &EventSender,
    state: &std::path::Path,
    trace: &std::path::Path,
    udid: Option<String>,
    socket: Option<std::ffi::OsString>,
) {
    event_tx
        .send(Event::Message("checking device readiness…".into()))
        .ok();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (engine, _holds) = match make_engine(event_tx, udid, socket, cancel) {
        Ok(v) => v,
        Err(e) => {
            event_tx
                .send(Event::Message(format!("device check failed: {e}")))
                .ok();
            return;
        }
    };
    match engine.check_device(state, trace).await {
        Ok(report) => {
            event_tx.send(Event::DeviceCheck(report)).ok();
        }
        Err(e) => {
            event_tx
                .send(Event::Message(format!("device check failed: {e:#}")))
                .ok();
        }
    }
}

/// Pull a fresh snapshot/journal (local writes only), then plan offline
/// and report sync-engine' own counts for the wizard preview.
async fn handle_plan_music(
    event_tx: &EventSender,
    source: &std::path::Path,
    state: &std::path::Path,
    udid: Option<String>,
    socket: Option<std::ffi::OsString>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    include: Option<Vec<String>>,
) {
    event_tx
        .send(Event::Message("planning sync…".into()))
        .ok();
    let fail = |event_tx: &EventSender, msg: String| {
        event_tx
            .send(Event::PlanPreview(PlanSummary {
                error: Some(msg),
                ..Default::default()
            }))
            .ok();
    };
    let (engine, _holds) = match make_engine(event_tx, udid, socket, cancel) {
        Ok(v) => v,
        Err(e) => {
            fail(event_tx, format!("{e}"));
            return;
        }
    };
    // Enable the engine's cross-run source cache (its CLI does this;
    // without it every app start re-hashes every candidate file).
    rustunes::engine::Engine::init_source_cache(state.join("source-cache"), true);
    // library=None: carry the journal forward without re-inspecting every
    // local file (the plan below inspects the selection itself). This
    // roughly halves preview time vs. inspecting in both phases.
    let pull_req = rustunes::engine::PullRequest {
        state,
        library: None,
        recursive: true,
        dry_run: false,
        seconds: 300,
        tracks_into: None,
    };
    let report = match engine.pull(pull_req).await {
        Ok(r) => r,
        Err(e) => {
            fail(event_tx, format!("pull failed: {e:#}"));
            return;
        }
    };
    let snapshot = report.run.join("snapshot");
    let subset = include.is_some();
    let selection = match &include {
        Some(list) => rustunes::engine::SelectionOptions {
            recursive: true,
            include: list.iter().cloned().collect(),
            exclude: std::collections::BTreeSet::new(),
        },
        None => rustunes::engine::SelectionOptions::default(),
    };
    let plan_req = rustunes::engine::PlanRequest {
        source,
        snapshot: &snapshot,
        journal: Some(&report.journal),
        output: None,
        selection: &selection,
        add_only: true,
        flac_to_alac: false,
    };
    match engine.plan(plan_req) {
        Ok(planned) => {
            // First planned addition + skip samples from the serialized
            // plan document (sync-engine keeps the Decision enum private).
            let plan_json: serde_json::Value =
                serde_json::from_slice(&planned.serialized).unwrap_or(serde_json::Value::Null);
            let mut first_addition: Option<String> = None;
            let mut skipped_sample: Vec<String> = Vec::new();
            // Serialized decisions are flattened: `decision` is a plain
            // string ("add"/"skip"/...) and skip details sit in sibling
            // `code`/`reason`/`message` fields on the source row.
            if let Some(sources) = plan_json["sources"].as_array() {
                for src in sources {
                    let rel = src["relative_path"].as_str().unwrap_or_default();
                    match src["decision"].as_str() {
                        Some("add") if first_addition.is_none() => {
                            first_addition = Some(rel.to_string());
                        }
                        Some("skip") if skipped_sample.len() < 3 => {
                            let code = src["code"].as_str().unwrap_or("skip");
                            let reason = src["reason"].as_str().unwrap_or_default();
                            let message = src["message"].as_str().unwrap_or_default();
                            let detail = if message.is_empty() || reason.contains(message) {
                                reason.to_string()
                            } else if reason.is_empty() {
                                message.to_string()
                            } else {
                                format!("{reason} ({message})")
                            };
                            skipped_sample.push(format!("{rel}: {code} — {detail}"));
                        }
                        _ => {}
                    }
                }
            }
            event_tx
                .send(Event::PlanPreview(PlanSummary {
                    additions: planned.additions,
                    matched: planned.matched,
                    updates: planned.updates,
                    conflicts: planned.conflicts,
                    skipped: planned.skipped,
                    first_addition,
                    subset,
                    skipped_sample,
                    error: None,
                }))
                .ok();
        }
        Err(e) => fail(event_tx, format!("plan failed: {e:#}")),
    }
}

/// Map a sync-engine engine event to GUI progress (None = not worth showing).
fn map_progress(ev: &rustunes::engine::Event<'_>) -> Option<MusicProgressEvent> {
    use rustunes::engine::Event as E;
    let mk = |phase: &'static str, current: usize, total: usize, detail: String| {
        Some(MusicProgressEvent {
            phase,
            current,
            total,
            detail,
        })
    };
    match ev {
        E::InspectingSources { done, total } => {
            mk("inspecting", *done, *total, "Inspecting sources".into())
        }
        E::Observation(obs) => match obs {
            rustunes::engine::Observation::InspectingSource { number, total, path, .. } => {
                mk("inspecting", *number, *total, format!("Inspecting {path}"))
            }
            rustunes::engine::Observation::RevalidatingSources { done, total } => {
                mk("inspecting", *done, *total, "Re-checking sources".into())
            }
            _ => None,
        },
        E::ComparingSources => mk("comparing", 0, 0, "Comparing with phone library".into()),
        E::ReadingDeviceSnapshot => mk("reading", 0, 0, "Reading phone library".into()),
        E::ReadingSavedSnapshot => mk("reading", 0, 0, "Reading saved snapshot".into()),
        E::AdditionStarted { number, total, source } => {
            mk("adding", *number, *total, format!("Adding {source}"))
        }
        E::InsertBatchStarted { number, batches, inserted, total, .. } => mk(
            "inserting",
            *inserted,
            *total,
            format!("Insert batch {number}/{batches}"),
        ),
        E::InsertBatchVerified { inserted, total, .. } => {
            mk("inserting", *inserted, *total, "Batch verified".into())
        }
        E::Uploading { source, sent, file_bytes, .. } => mk(
            "uploading",
            *sent as usize,
            *file_bytes as usize,
            source
                .map(|src| format!("Uploading {src}"))
                .unwrap_or_else(|| "Uploading track".into()),
        ),
        E::CheckingCover { number, total } => {
            mk("artwork", *number, *total, "Checking artwork".into())
        }
        E::SyncContinuing { remaining } => {
            mk("continuing", 0, 0, format!("{remaining} remaining"))
        }
        E::SyncResuming(reason) => mk("resuming", 0, 0, reason.to_string()),
        E::PlanReady(_) => mk("planned", 0, 0, "Plan ready".into()),
        E::SyncBlocked(_) => mk("blocked", 0, 0, "Blocked — nothing sent".into()),
        _ => None,
    }
}

/// Truthful completion message from the sync-engine result (never call a
/// Blocked outcome "done").
fn sync_outcome_message(result: &rustunes::engine::SyncResult, holds: &[String]) -> String {
    use rustunes::engine::SyncOutcome;
    match result.outcome {
        SyncOutcome::Completed => {
            let mut m = format!(
                "music sync: done · {} covers verified",
                result.managed_covers_verified
            );
            if !result.skipped.is_empty() {
                m.push_str(&format!(" · {} skipped", result.skipped.len()));
                if let Some(s) = result.skipped.first() {
                    m.push_str(&format!(" (first: {} — {})", s.path, s.reason));
                }
            }
            if result.covers_left_out > 0 {
                m.push_str(&format!(" · {} covers left out", result.covers_left_out));
            }
            if result.removed > 0 {
                m.push_str(&format!(" · {} removed", result.removed));
            }
            m
        }
        SyncOutcome::Blocked => {
            if holds.is_empty() {
                "music sync blocked — nothing was sent".into()
            } else {
                format!("music sync blocked: {}", holds.join("; "))
            }
        }
        SyncOutcome::Preflight => "music sync: preflight only (dry run)".into(),
    }
}
