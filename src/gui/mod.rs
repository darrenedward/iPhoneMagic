//! # iPhoneMagic GUI
//!
//! Three-column shell modelled on the approved prototype:
//!
//! ```text
//! ┌────────────┬───────────────────────────────────────┬───────────┐
//! │ device     │  [Music] [Photos] [Contacts] [Files]  │ inspector │
//! │ + section  │  ───────────────────────────────────  │ (context  │
//! │   nav      │  title                          search│  per      │
//! │            │  content                              │  section) │
//! └────────────┴───────────────────────────────────────┴───────────┘
//! ```
//!
//! All blocking I/O runs in a dedicated worker thread behind an mpsc queue
//! so the frame never stalls.

pub mod icons;
pub mod inspector;
pub mod rail;
pub mod sections;
pub mod music_player;
pub mod settings;
pub mod tabbar;
pub mod theme;
pub mod worker;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use eframe::egui;
use eframe::egui::TextureHandle;

use crate::afc::FsEntry;
use crate::catalog::CatalogJson;
use worker::{Cmd, Event};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Music,
    Photos,
    Contacts,
    Files,
    Backup,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MusicFilter {
    All,
    RecentlyPlayed,
    TopRated,
    OnDevice,
    /// Also present in the local music folder (scan match).
    OnBoth,
    /// On the phone but not matched in the local folder.
    PhoneOnly,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SortCol {
    Title,
    Artist,
    Album,
    Time,
    Plays,
    Rating,
}

/// Music section sub-view: the A library (default), the guided wizard,
/// the local-library browser, or playlists.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MusicView {
    Library,
    Wizard,
    Local,
    Playlists,
    /// Grouped phone-artist browser (rail iPhone Library -> Artists).
    PhoneArtists,
    /// Phone album grid (rail iPhone Library -> Albums).
    PhoneAlbums,
}

/// Sentinel photo_path for the merged Library view (all DCIM
/// buckets, newest first) — handled specially by the worker.
pub const PHOTOS_ALL: &str = "/DCIM/ALL";

/// Where staged DB + normalization scratch live for GUI sessions.
pub fn stage_dir() -> PathBuf {
    PathBuf::from("/tmp/iphonemagic-catalog")
}

pub struct FilesApp {
    // connection + worker
    pub connected: bool,
    pub device_card: Option<worker::DeviceCard>,
    pub device_field: String,
    pub status: String,
    tx: Option<Sender<Cmd>>,
    rx: Arc<Mutex<Option<Receiver<Event>>>>,
    egui_ctx: egui::Context,
    handle: Option<JoinHandle<()>>,
    booted: bool,

    // shell
    pub section: Section,
    pub settings: settings::Settings,

    // local music player
    pub player: Option<music_player::LocalPlayer>,

    // music
    pub catalog: Option<Arc<CatalogJson>>,
    pub music_filter: MusicFilter,
    pub search: String,
    pub sort_col: Option<SortCol>,
    pub sort_asc: bool,
    pub selected_track: Option<u64>,
    pub export_dir: PathBuf,
    /// Album covers decoded from the device, keyed by album sync_id.
    pub artwork: HashMap<u64, TextureHandle>,
    /// Albums whose cover pull is already queued, so we ask once per album.
    pub artwork_requested: HashSet<u64>,
    /// Local embedded covers decoded on demand, keyed by
    /// "artist|album" (normalized); `None` = tried, file has no cover.
    pub local_art: HashMap<String, Option<TextureHandle>>,
    /// A library (default) vs guided-wizard sub-view of the Music section.
    pub music_view: MusicView,
    pub wizard_step: u8,
    pub wizard_dir: settings::SyncDirection,
    pub wizard_artwork: bool,
    /// Cached local-folder scan + catalogue diff (see sections::music::scan).
    pub local_scan: Option<sections::music::scan::LocalScan>,
    /// Local-library view state: selected file, sort mode
    /// (0 title / 1 artist / 2 album), computer-only filter.
    pub selected_local: Option<PathBuf>,
    pub local_sort: u8,
    pub local_computer_only: bool,
    /// Playlists centre view state.
    pub device_check: Option<serde_json::Value>,
    pub device_check_loading: bool,
    pub device_check_tried: bool,
    pub plan_summary: Option<worker::PlanSummary>,
    pub plan_loading: bool,
    /// Live progress for an in-flight plan (label + determinate counts).
    pub plan_progress_label: String,
    pub plan_progress_current: usize,
    pub plan_progress_total: usize,
    pub fixture_one: bool,
    pub selected_playlist: Option<usize>,
    /// Index into `catalog.playlists` (phone playlists) when viewing one.
    pub selected_phone_playlist: Option<usize>,
    pub new_playlist_name: String,
    /// Multi-selection for drag-to-playlist (phone sync_ids / local paths).
    pub selected_tracks: std::collections::HashSet<u64>,
    pub selected_local_many: std::collections::HashSet<PathBuf>,
    /// Paths being dragged from a song table (cleared on release).
    pub drag_payload: Option<Vec<PathBuf>>,
    /// Recently-dropped playlist row to flash briefly (idx, when).
    pub playlist_drop_flash: Option<(usize, std::time::Instant)>,
    /// Pending destructive confirmation: sync_ids to remove from phone.
    pub confirm_remove_tracks: Option<Vec<u64>>,
    /// Pending destructive confirmation: DCIM paths to delete from phone.
    pub confirm_remove_photos: Option<Vec<String>>,
    /// Manual drag tracking: origin point + pending payload keyed by row.
    pub drag_origin: Option<egui::Pos2>,
    pub drag_pending: Option<(String, Vec<PathBuf>)>,
    /// Live music-sync progress (progress window + wizard step 3).
    pub sync_progress: Option<sections::music::progress::SyncProgress>,
    /// After a successful sync to the phone, reload the catalogue
    /// first, then push local playlists (new tracks need their
    /// post-sync sync_ids before membership can resolve).
    pub pending_playlist_push: bool,
    /// Cancellation flag for the running rustunes sync, if any.
    pub sync_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,

    // photos
    pub photos: Arc<Vec<FsEntry>>,
    pub photo_path: String,
    pub photo_export_dir: PathBuf,
    pub selected_photo: Option<String>,
    pub photos_loaded: bool,
    /// Real camera-roll previews decoded from iOS's thumbnail cache.
    pub photo_thumbs: HashMap<String, TextureHandle>,
    /// Photos whose preview pull is already queued.
    pub photo_thumbs_requested: HashSet<String>,
    /// Centre shows the Local Library (local folder) instead of the phone.
    pub photo_local: bool,
    /// Contacts workspace (app-internal editable store, merged from
    /// the selected desktop address book). Loaded lazily on first
    /// visit to the Contacts section.
    pub contacts: Vec<crate::contacts::Contact>,
    pub contacts_loaded: bool,
    pub selected_contact: Option<u64>,
    pub contact_search: String,
    /// Editor has unsaved changes (cleared on save / successful sync).
    pub contacts_dirty: bool,
    /// Two-click confirm guards for writing to the iPhone.
    pub contacts_push_armed: bool,
    pub contacts_delete_armed: Option<i64>,
    pub contacts_tb_armed: bool,
    /// Modal prompt shown when Thunderbird is running and a sync to
    /// it was requested (it must be closed before write-back).
    pub contacts_tb_blocked: bool,
    /// Contacts sync wizard (rail Sync button): 0 off, 1 choose,
    /// 2 preview, 3 sync. Centre pane shows it instead of the form.
    pub contacts_wizard_step: u8,
    pub contacts_wiz_tb: bool,
    pub contacts_wiz_phone: bool,
    pub contacts_wiz_push_phone: bool,
    pub contacts_wiz_sync_tb: bool,
    /// Last preview read (unmerged incoming records per source).
    pub contacts_preview_tb: Option<Vec<crate::contacts::Contact>>,
    pub contacts_preview_phone: Option<Vec<crate::contacts::Contact>>,
    pub contacts_preview_error: Option<String>,
    /// Wizard step-3 run state (Music/Photos wizard pattern):
    /// busy while the action queue drains, log lines from worker
    /// messages, done summary, elapsed clock, pending action codes
    /// (1 TB import, 2 phone import, 3 TB sync, 4 phone push).
    pub contacts_wizard_busy: bool,
    pub contacts_wizard_done: Option<String>,
    pub contacts_wizard_log: Vec<String>,
    pub contacts_wizard_started: Option<std::time::Instant>,
    pub contacts_wizard_queue: Vec<u8>,
    /// Per-record wizard review decisions keyed by
    /// `contacts::merge_decision_key`: 0 merge (incoming wins),
    /// 1 keep workspace, 2 keep separate.
    pub contacts_merge_decisions: std::collections::HashMap<String, u8>,
    /// "Will merge in" total captured at Start sync for the done tiles.
    pub contacts_wizard_merged_in: usize,
    /// Scanned local photos (settings.photos_dir), newest first.
    pub local_photos: Vec<crate::gui::sections::photos_local::LocalPhoto>,
    /// Which directory `local_photos` was scanned from.
    pub local_photos_dir: PathBuf,
    /// Decoded local thumbnails by path (failures remembered separately).
    pub local_photo_thumbs: HashMap<PathBuf, TextureHandle>,
    pub local_photo_thumbs_tried: HashSet<PathBuf>,
    /// Local photos selected for push-to-phone.
    pub selected_local_photos: HashSet<PathBuf>,
    /// Local photo expanded in the viewer, if any.
    pub photo_local_viewer: Option<PathBuf>,
    /// Phone video download in flight for playback (remote path).
    pub photo_pending_play: Option<String>,
    /// Embedded video playback: latest decoded frame texture.
    pub video_tex: Option<TextureHandle>,
    pub video_w: u32,
    pub video_h: u32,
    pub video_playing: bool,
    pub video_pos: f64,
    pub video_duration: f64,
    pub video_fps: f64,
    pub video_source: Option<PathBuf>,
    pub video_ended: bool,
    /// Shared PCM buffer fed by worker audio chunks; the rodio sink
    /// pulls from it (silence while the decoder catches up).
    pub video_audio_buf:
        std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<i16>>>,
    pub video_audio_stream:
        Option<(rodio::OutputStream, rodio::OutputStreamHandle)>,
    pub video_audio_sink: Option<rodio::Sink>,
    pub video_audio_done: bool,
    pub media_volume: f32,
    /// Decoded viewer texture for `photo_local_viewer`.
    pub photo_local_viewer_tex: Option<(PathBuf, TextureHandle)>,
    /// Real phone albums from Photos.sqlite (title, count, members).
    pub photo_albums: Vec<crate::photoalbums::AlbumInfo>,
    /// Album the Library grid is filtered to, if any.
    pub photo_album_filter: Option<i64>,
    /// Photos sync wizard: 0 off, 1 choose, 2 preview, 3 sync.
    pub photo_wizard_step: u8,
    pub photo_wizard_dir: settings::SyncDirection,
    pub photo_wizard_include_albums: bool,
    pub photo_wizard_plan: Option<crate::gui::worker::PhotoSyncPlanSummary>,
    /// Wizard probable-duplicate confirmations ("local|phone_remote"
    /// keys): ticked = same photo, link via manifest, don't copy.
    pub photo_wizard_probable_ok: HashSet<String>,
    /// Wizard action: 0 push local to library, 1 push local into
    /// album, 2 link phone photos into album.
    pub photo_wizard_action: u8,
    /// Wizard album target: existing album id (when not new).
    pub photo_wizard_album: Option<i64>,
    pub photo_wizard_album_new: bool,
    pub photo_wizard_new_album: String,
    /// Phone photos selected in the wizard (full DCIM paths).
    pub photo_wizard_phone_sel: HashSet<String>,
    /// Phone photos multi-selected in the grid (click / Ctrl+click).
    pub photo_sel: HashSet<String>,
    /// Phone paths being dragged onto an album (past threshold).
    pub photo_drag_phone: Option<Vec<String>>,
    pub photo_drag_pending: Option<String>,
    /// Local files being dragged onto an album.
    pub photo_drag_local_files: Option<Vec<PathBuf>>,
    pub photo_drag_local_pending: Option<PathBuf>,
    /// Album row rects from the last rail render (drop targets).
    pub photo_album_row_rects: Vec<(i64, eframe::egui::Rect)>,
    /// Recently-dropped album to flash briefly (id, when).
    pub photo_drop_flash: Option<(i64, std::time::Instant)>,
    pub photo_wizard_busy: bool,
    /// Photo-operation progress panel state (push / album ops).
    pub photo_op_title: String,
    pub photo_op_log: Vec<String>,
    pub photo_op_busy: bool,
    pub photo_op_done: Option<String>,
    /// When the current op finished (auto-dismisses the panel).
    pub photo_op_done_at: Option<std::time::Instant>,
    pub photo_op_started: Option<std::time::Instant>,
    pub photo_wizard_log: Vec<String>,
    pub photo_wizard_done: Option<String>,
    /// Rail "new album" name field.
    pub photo_new_album: String,
    /// Rail new-album inline editor open.
    pub photo_new_album_editing: bool,
    /// Album list already requested this session.
    pub photo_albums_requested: bool,
    /// DCIM subfolders (100APPLE, ...) from the last /DCIM listing,
    /// kept for the rail while browsing inside one of them.
    pub dcim_folders: Vec<(String, String)>,
    /// Initial Library (all-folders) load has not succeeded yet;
    /// empty listings retry (throttled) until it does.
    pub auto_dcim_pending: bool,
    /// Photos kind filter: 0 all · 1 photos · 2 videos.
    pub photo_kind: u8,
    /// Throttle for retrying an empty first /DCIM listing (device
    /// hiccups can make the first listing come back empty).
    pub dcim_last_try: Option<std::time::Instant>,
    /// Photo currently expanded in the viewer, if any.
    pub photo_viewer: Option<String>,
    /// Full-resolution decoded originals for the viewer.
    pub photo_full: HashMap<String, TextureHandle>,
    /// Originals whose pull is already queued.
    pub photo_full_requested: HashSet<String>,

    // files
    pub current_path: String,
    pub entries: Vec<FsEntry>,
    pub results: Vec<String>,
    pub pull_local_path: PathBuf,
    pub push_remote_path: PathBuf,
    pub files_loaded: bool,
}

/// Shared destructive-confirmation modal. Returns Some(true) when
/// confirmed this frame, Some(false) when cancelled, None while open.
fn danger_confirm(ctx: &egui::Context, title: &str, body: &str) -> Option<bool> {
    let mut result = None;
    egui::Window::new(title)
        .collapsible(false)
        .resizable(false)
        .fixed_size([360.0, 152.0])
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_max_width(340.0);
            ui.label(
                egui::RichText::new(body)
                    .size(12.5)
                    .color(theme::TEXT_BODY),
            );
            ui.add_space(14.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_sized(
                        [115.0, 30.0],
                        egui::Button::new(
                            egui::RichText::new("Remove")
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(theme::ACCENT),
                    )
                    .clicked()
                {
                    result = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    result = Some(false);
                }
            });
        });
    result
}

impl FilesApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::install(&cc.egui_ctx);
        let loaded_settings = settings::Settings::load();
        let photo_export_dir = if loaded_settings.photo_export_dir.as_os_str().is_empty() {
            // Unset import folder = the Local photos directory, so
            // pulled photos show up in Local Library immediately.
            if loaded_settings.photos_dir.as_os_str().is_empty() {
                default_export_dir("Pictures/iPhoneMagic-import")
            } else {
                loaded_settings.photos_dir.clone()
            }
        } else {
            loaded_settings.photo_export_dir.clone()
        };
        FilesApp {
            connected: false,
            egui_ctx: cc.egui_ctx.clone(),
            device_card: None,
            device_field: String::new(),
            status: "starting…".to_string(),
            tx: None,
            rx: Arc::new(Mutex::new(None)),
            handle: None,
            booted: false,
            section: Section::Music,
            settings: loaded_settings,
            player: music_player::LocalPlayer::new().ok(),
            catalog: None,
            music_filter: MusicFilter::All,
            search: String::new(),
            sort_col: Some(SortCol::Artist),
            sort_asc: true,
            selected_track: None,
            export_dir: default_export_dir("Music/iPhoneMagic-export"),
            artwork: HashMap::new(),
            artwork_requested: HashSet::new(),
            local_art: HashMap::new(),
            music_view: MusicView::Library,
            wizard_step: 1,
            wizard_dir: settings::SyncDirection::LocalToPhone,
            wizard_artwork: true,
            sync_cancel: None,
            local_scan: None,
            selected_local: None,
            local_sort: 0,
            local_computer_only: false,
            device_check: None,
            device_check_loading: false,
            device_check_tried: false,
            plan_summary: None,
            plan_loading: false,
            plan_progress_label: String::new(),
            plan_progress_current: 0,
            plan_progress_total: 0,
            fixture_one: false,
            selected_playlist: None,
            selected_phone_playlist: None,
            new_playlist_name: String::new(),
            selected_tracks: std::collections::HashSet::new(),
            selected_local_many: std::collections::HashSet::new(),
            drag_payload: None,
            playlist_drop_flash: None,
            confirm_remove_tracks: None,
            confirm_remove_photos: None,
            drag_origin: None,
            drag_pending: None,
            sync_progress: None,
            pending_playlist_push: false,
            photos: Arc::new(Vec::new()),
            photo_path: PHOTOS_ALL.to_string(),
            photo_export_dir,
            selected_photo: None,
            photos_loaded: false,
            photo_thumbs: HashMap::new(),
            photo_thumbs_requested: HashSet::new(),
            photo_local: false,
            contacts: Vec::new(),
            contacts_loaded: false,
            selected_contact: None,
            contact_search: String::new(),
            contacts_dirty: false,
            contacts_push_armed: false,
            contacts_delete_armed: None,
            contacts_tb_armed: false,
            contacts_tb_blocked: false,
            contacts_wizard_step: 0,
            contacts_wiz_tb: true,
            contacts_wiz_phone: true,
            contacts_wiz_push_phone: false,
            contacts_wiz_sync_tb: false,
            contacts_preview_tb: None,
            contacts_preview_phone: None,
            contacts_preview_error: None,
            contacts_wizard_busy: false,
            contacts_wizard_done: None,
            contacts_wizard_log: Vec::new(),
            contacts_wizard_started: None,
            contacts_wizard_queue: Vec::new(),
            contacts_merge_decisions: std::collections::HashMap::new(),
            contacts_wizard_merged_in: 0,
            local_photos: Vec::new(),
            local_photos_dir: PathBuf::new(),
            local_photo_thumbs: HashMap::new(),
            local_photo_thumbs_tried: HashSet::new(),
            selected_local_photos: HashSet::new(),
            photo_local_viewer: None,
            photo_local_viewer_tex: None,
            photo_pending_play: None,
            video_tex: None,
            video_w: 0,
            video_h: 0,
            video_playing: false,
            video_pos: 0.0,
            video_duration: 0.0,
            video_fps: 0.0,
            video_source: None,
            video_ended: false,
            video_audio_buf: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::VecDeque::new(),
            )),
            video_audio_stream: None,
            video_audio_sink: None,
            video_audio_done: false,
            media_volume: 1.0,
            photo_albums: Vec::new(),
            photo_album_filter: None,
            photo_wizard_step: 0,
            photo_wizard_dir: settings::SyncDirection::TwoWay,
            photo_wizard_include_albums: true,
            photo_wizard_plan: None,
            photo_wizard_probable_ok: HashSet::new(),
            photo_wizard_action: 0,
            photo_wizard_album: None,
            photo_wizard_album_new: false,
            photo_wizard_new_album: String::new(),
            photo_wizard_phone_sel: HashSet::new(),
            photo_sel: HashSet::new(),
            photo_drag_phone: None,
            photo_drag_pending: None,
            photo_drag_local_files: None,
            photo_drag_local_pending: None,
            photo_album_row_rects: Vec::new(),
            photo_drop_flash: None,
            photo_wizard_busy: false,
            photo_op_title: String::new(),
            photo_op_log: Vec::new(),
            photo_op_busy: false,
            photo_op_done: None,
            photo_op_done_at: None,
            photo_op_started: None,
            photo_wizard_log: Vec::new(),
            photo_wizard_done: None,
            photo_new_album: String::new(),
            photo_new_album_editing: false,
            photo_albums_requested: false,
            dcim_folders: Vec::new(),
            auto_dcim_pending: true,
            photo_kind: 0,
            dcim_last_try: None,
            photo_viewer: None,
            photo_full: HashMap::new(),
            photo_full_requested: HashSet::new(),
            current_path: "/".to_string(),
            entries: Vec::new(),
            results: Vec::new(),
            pull_local_path: PathBuf::from("/tmp"),
            push_remote_path: PathBuf::from("/tmp-iphonemagic-pull"),
            files_loaded: false,
        }
    }

    fn spawn_worker(&mut self) {
        if self.handle.is_some() {
            return;
        }
        let (tx, rx) = channel::<Cmd>();
        let (event_tx, event_rx) = channel::<Event>();
        let event_tx = worker::EventSender::new(event_tx, self.egui_ctx.clone());
        self.tx = Some(tx);
        *self.rx.lock().unwrap() = Some(event_rx);
        // Large stack: engine async frames (snapshot capture etc.)
        // are multi-MB in debug builds and overflowed at 2-8MB.
        let handle = std::thread::Builder::new()
            .name("iphonemagic-worker".to_string())
            .stack_size(128 * 1024 * 1024)
            .spawn(move || worker::run(rx, event_tx))
            .expect("spawn worker thread");
        self.handle = Some(handle);
    }

    /// One shared volume for music + video playback: both pink
    /// volume lines drive this; both sinks follow.
    pub fn set_media_volume(&mut self, v: f32) {
        let v = v.clamp(0.0, 1.0);
        self.media_volume = v;
        if let Some(p) = self.player.as_mut() {
            p.set_volume(v);
        }
        if let Some(s) = &self.video_audio_sink {
            s.set_volume(v);
        }
    }

    /// Remove phone tracks via an engine sync with named removals
    /// (their local files are excluded from re-adding; the local
    /// files themselves stay). Gated like sync: needs music folder
    /// + backup acknowledgement, and no other sync running.
    pub fn remove_tracks_from_phone(&mut self, ids: &[u64]) {
        if ids.is_empty() {
            return;
        }
        if crate::gui::sections::music::progress::is_running(self) {
            self.status = "a sync is already running".into();
            return;
        }
        if self.settings.music_dir.as_os_str().is_empty() || !self.settings.acknowledged_backup {
            self.status =
                "set a music folder and acknowledge backup in Settings first".into();
            return;
        }
        let mut exclude = Vec::new();
        if let Some(cat) = self.catalog.clone() {
            for (i, t) in cat.tracks.iter().enumerate() {
                if ids.contains(&t.sync_id) {
                    if let Some(p) = self.local_path_for_track(i) {
                        exclude.push(p.to_path_buf());
                    }
                }
            }
        }
        crate::gui::sections::music::progress::launch(
            self,
            crate::gui::settings::SyncDirection::LocalToPhone,
            None,
            None,
            None,
            ids.to_vec(),
            exclude,
        );
        self.selected_tracks.clear();
        self.status = format!("removing {} track(s) from iPhone…", ids.len());
    }

    /// Push local user playlists to the phone by name (locked
    /// MediaLibrary surgery). Tracks without a phone/catalog
    /// match are skipped and reported. Also runs automatically
    /// after a successful music sync to the phone.
    pub fn push_user_playlists(&mut self) -> Option<usize> {
        if self.settings.playlists.is_empty() {
            self.status = "no local playlists to send".into();
            return None;
        }
        let Some(cat) = self.catalog.clone() else {
            self.status = "load the library first".into();
            return None;
        };
        let mut by_path: std::collections::HashMap<PathBuf, u64> = Default::default();
        for (i, t) in cat.tracks.iter().enumerate() {
            if let Some(p) = self.local_path_for_track(i) {
                by_path.insert(p.to_path_buf(), t.sync_id);
            }
        }
        let mut resolved: Vec<(String, Vec<u64>)> = Vec::new();
        let mut skipped = 0usize;
        for pl in &self.settings.playlists {
            let ids: Vec<u64> = pl
                .paths
                .iter()
                .filter_map(|p| by_path.get(p).copied())
                .collect();
            skipped += pl.paths.len() - ids.len();
            if !ids.is_empty() {
                resolved.push((pl.name.clone(), ids));
            }
        }
        if resolved.is_empty() {
            self.status =
                "no playlist tracks are on the phone yet — sync music first".into();
            return None;
        }
        let count = resolved.len();
        let state = crate::gui::settings::effective_state_dir(&self.settings);
        self.send_cmd(crate::gui::worker::Cmd::MusicPlaylistsPush {
            state,
            playlists: resolved,
        });
        self.status = if skipped > 0 {
            format!(
                "sending {count} playlist(s) to iPhone… ({skipped} track(s) not on phone yet, skipped)"
            )
        } else {
            format!("sending {count} playlist(s) to iPhone…")
        };
        if let Some(p) = self.sync_progress.as_mut() {
            p.playlists_sent = Some(count);
        }
        Some(count)
    }

    /// Play a phone-only track: download to the local cache
    /// (`music-cache/<sync_id>.<ext>`) once, then play from there.
    pub fn preview_phone_track(&mut self, sync_id: u64, afc_path: &str) {
        let ext = afc_path
            .rsplit('.')
            .next()
            .filter(|e| !e.is_empty() && e.len() <= 5)
            .unwrap_or("m4a");
        let local = crate::gui::settings::effective_state_dir(&self.settings)
            .join("music-cache")
            .join(format!("{sync_id}.{ext}"));
        if local.exists() {
            match self.player.as_mut() {
                Some(player) => {
                    if !player.load_files(vec![local], 0) {
                        self.status =
                            "couldn't play that track (unsupported format?)".into();
                    }
                }
                None => self.status = "no audio output available".into(),
            }
            return;
        }
        self.status = "downloading preview…".into();
        self.send_cmd(crate::gui::worker::Cmd::MusicPreview {
            remote: afc_path.to_string(),
            local,
        });
    }

    pub fn send_cmd(&mut self, cmd: Cmd) {
        self.spawn_worker();
        if let Some(tx) = &self.tx {
            let _ = tx.send(cmd);
        }
    }

    /// Add local files to a user playlist (deduped), persist, report.
    /// Remove files from a user playlist (row dropdown toggle-off).
    pub fn remove_files_from_playlist(&mut self, idx: usize, paths: &[PathBuf]) {
        let name = {
            let Some(pl) = self.settings.playlists.get_mut(idx) else {
                return;
            };
            let before = pl.paths.len();
            pl.paths.retain(|p| !paths.contains(p));
            if pl.paths.len() == before {
                return;
            }
            pl.name.clone()
        };
        let _ = self.settings.save();
        self.status = format!("removed from {name}");
    }

    pub fn add_files_to_playlist(&mut self, idx: usize, paths: &[PathBuf]) {
        let mut added = 0usize;
        let mut skipped = 0usize;
        let name = {
            let Some(pl) = self.settings.playlists.get_mut(idx) else {
                return;
            };
            for path in paths {
                if pl.paths.contains(path) {
                    skipped += 1;
                } else {
                    pl.paths.push(path.clone());
                    added += 1;
                }
            }
            pl.name.clone()
        };
        let _ = self.settings.save();
        self.status = if skipped > 0 {
            format!("added {added} to {name} ({skipped} already there)")
        } else {
            format!("added {added} to {name}")
        };
    }

    /// Ask the running rustunes sync to stop at its next checkpoint.
    pub fn cancel_sync(&mut self) {
        if let Some(flag) = &self.sync_cancel {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            self.status = "cancelling sync…".into();
        }
    }

    /// Queue the read-only rustunes readiness check (once at a time).
    pub fn request_device_check(&mut self) {
        if self.device_check_loading {
            return;
        }
        self.device_check_loading = true;
        self.device_check_tried = true;
        let state = settings::effective_state_dir(&self.settings);
        let trace = state.join("device-check-trace");
        self.send_cmd(Cmd::CheckDevice {
            state,
            trace,
            udid: self.settings.udid_opt(),
            socket: settings::effective_usbmuxd_socket(&self.settings),
        });
    }

    /// Queue pull+plan so the wizard preview uses rustunes' own counts.
    pub fn request_plan(&mut self) {
        if self.plan_loading {
            return;
        }
        self.plan_loading = true;
        // Plan only over files our scan believes are not on the phone:
        // the engine inspect/hash pass then covers candidates, not the
        // whole 4.5 GB folder (minutes saved per preview).
        let include = match self.wizard_dir {
            settings::SyncDirection::PhoneToLocal => None,
            _ => self.local_scan.as_ref().and_then(|scan| {
                let root = self.settings.music_dir.clone();
                let list: Vec<String> = scan
                    .local_only
                    .iter()
                    .filter_map(|f| {
                        f.path
                            .strip_prefix(&root)
                            .ok()
                            .map(|r| r.to_string_lossy().replace('\\', "/"))
                    })
                    .collect();
                if list.is_empty() {
                    None
                } else {
                    Some(list)
                }
            }),
        };
        self.send_cmd(Cmd::PlanMusic {
            source: self.settings.music_dir.clone(),
            state: settings::effective_state_dir(&self.settings),
            host_name: self.settings.rustunes_host_name.clone(),
            udid: self.settings.udid_opt(),
            socket: settings::effective_usbmuxd_socket(&self.settings),
            cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            include,
        });
    }

    pub fn action_connect(&mut self) {
        let udid = self.device_field.clone();
        self.status = "connecting …".to_string();
        self.send_cmd(Cmd::Connect { udid });
    }

    pub fn action_ls(&mut self, path: String) {
        self.current_path = path.clone();
        self.status = format!("scanning {path}…");
        self.send_cmd(Cmd::Navigate { path });
    }

    /// Begin a tracked photo operation (progress panel).
    pub fn photo_op_start(&mut self, title: &str) {
        self.photo_op_title = title.to_string();
        self.photo_op_log.clear();
        self.photo_op_log.push("starting…".into());
        self.photo_op_busy = true;
        self.photo_op_done = None;
        self.photo_op_done_at = None;
        self.photo_op_started = Some(std::time::Instant::now());
    }

    pub fn nav_photos(&mut self, path: String) {
        crate::gui::sections::photos_overlays::stop_video(self);
        self.photo_path = path.clone();
        self.selected_photo = None;
        self.photo_viewer = None;
        self.photo_local = false;
        self.status = format!("listing {path}…");
        self.send_cmd(Cmd::ListPhotos { path });
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        let mut pending = Vec::new();
        {
            let guard = self.rx.lock().unwrap();
            if let Some(rx) = guard.as_ref() {
                while let Ok(ev) = rx.try_recv() {
                    pending.push(ev);
                }
            }
        }
        let had_events = !pending.is_empty();
        let mut pending_frame: Option<(u32, u32, Vec<u8>, u64)> = None;
        for ev in pending {
            match ev {
                Event::Entries(entries) => {
                    self.entries = entries.clone();
                    self.results = entries
                        .into_iter()
                        .map(|e| {
                            let icon = if e.is_dir { "📁" } else { "📄" };
                            format!("{} {}", icon, e.full_path)
                        })
                        .collect();
                    self.status = "listed".into();
                }
                Event::Photos { path, entries } => {
                    let n = entries.iter().filter(|e| !e.is_dir).count();
                    let mut retry_initial = false;
                    if path == "/DCIM" {
                        let mut dirs: Vec<(String, String)> = entries
                            .iter()
                            .filter(|e| e.is_dir)
                            .map(|e| (e.full_path.clone(), e.name.clone()))
                            .collect();
                        dirs.sort_by(|a, b| a.1.cmp(&b.1));
                        self.dcim_folders = dirs;
                    } else if path == PHOTOS_ALL {
                        // Rail folder list: distinct parent buckets.
                        let mut dirs: Vec<(String, String)> = Vec::new();
                        for e in &entries {
                            if let Some(parent) =
                                e.full_path.rsplit_once('/').map(|(p, _)| p.to_string())
                            {
                                let name =
                                    parent.rsplit('/').next().unwrap_or("").to_string();
                                if !dirs.iter().any(|(p, _)| *p == parent) {
                                    dirs.push((parent, name));
                                }
                            }
                        }
                        dirs.sort_by(|a, b| a.1.cmp(&b.1));
                        self.dcim_folders = dirs;
                        if entries.is_empty() && self.auto_dcim_pending {
                            retry_initial = true;
                        } else {
                            self.auto_dcim_pending = false;
                        }
                    }
                    self.photo_path = path.clone();
                    self.photos = Arc::new(entries);
                    self.photos_loaded = true;
                    self.status = format!("{n} items in {path}");
                    if retry_initial {
                        self.photos_loaded = false;
                    }
                }
                Event::PhotoPlayReady { local_path } => {
                    let pending_remote = self.photo_pending_play.take();
                    let ffmpeg = crate::gui::sections::photos_overlays::ffmpeg_cmd(
                        &self.settings.ffmpeg_path,
                    );
                    // Poster for the grid tile from the downloaded file.
                    if let Some(remote) = &pending_remote {
                        if let Some(jpeg) =
                            crate::gui::sections::photos_overlays::ffmpeg_jpeg(&ffmpeg, &local_path)
                        {
                            if let Ok(img) = image::load_from_memory(&jpeg) {
                                let rgba = img.thumbnail(256, 256).to_rgba8();
                                let size = [rgba.width() as usize, rgba.height() as usize];
                                let pixels = eframe::egui::ColorImage::from_rgba_unmultiplied(
                                    size,
                                    rgba.as_raw(),
                                );
                                let tex = ctx.load_texture(
                                    format!("photo-thumb-{remote}"),
                                    pixels,
                                    eframe::egui::TextureOptions::LINEAR,
                                );
                                self.photo_thumbs.insert(remote.clone(), tex);
                            }
                        }
                    }
                    crate::gui::sections::photos_overlays::start_embedded(self, local_path.clone());
                    self.status = format!("playing {}", local_path.display());
                }
                Event::MusicPreviewReady { local_path } => {
                    match self.player.as_mut() {
                        Some(player) => {
                            if !player.load_files(vec![local_path], 0) {
                                self.status =
                                    "couldn't play that track (unsupported format?)".into();
                            }
                        }
                        None => self.status = "no audio output available".into(),
                    }
                }
                Event::VideoInfo { duration, fps } => {
                    self.video_duration = duration;
                    self.video_fps = fps;
                    self.video_playing = true;
                    self.video_ended = false;
                }
                Event::VideoFrame { width, height, bytes, index } => {
                    pending_frame = Some((width, height, bytes, index));
                }
                Event::VideoEnded => {
                    self.video_playing = false;
                    self.video_ended = true;
                    if self.video_duration > 0.0 {
                        self.video_pos = self.video_duration;
                    }
                }
                Event::VideoAudio { bytes } => {
                    {
                        let mut buf = self.video_audio_buf.lock().unwrap();
                        for c in bytes.chunks_exact(2) {
                            buf.push_back(i16::from_le_bytes([c[0], c[1]]));
                        }
                    }
                    crate::gui::sections::photos_overlays::ensure_video_audio_sink(self);
                }
                Event::VideoAudioEnded => {
                    self.video_audio_done = true;
                }
                Event::ContactsLoaded(list) => {
                    self.contacts = list;
                    self.contacts_loaded = true;
                    self.contacts_dirty = false;
                    // Wizard step 3: each successful action lands
                    // here — dispatch the next queued action.
                    if self.contacts_wizard_step == 3 && self.contacts_wizard_busy {
                        crate::gui::sections::contacts_wizard::dispatch_next(self);
                    }
                }
                Event::ContactsPreview { tb, phone, error } => {
                    self.contacts_preview_tb = Some(tb);
                    self.contacts_preview_phone = Some(phone);
                    self.contacts_preview_error = error;
                    self.contacts_wizard_busy = false;
                }
                Event::PhotoAlbums(list) => {
                    let n = list.len();
                    self.photo_albums = list;
                    if self.photo_op_title == "Loading phone albums…" {
                        // Done loading: dismiss the panel outright.
                        // It only reappears on the next explicit load
                        // (plug-in / Rescan), via photo_op_start.
                        self.photo_op_busy = false;
                        self.photo_op_done = None;
                        self.photo_op_done_at = None;
                        self.photo_op_title.clear();
                        self.photo_op_log.clear();
                        self.status = format!("{n} phone albums loaded");
                    }
                }
                Event::PhotoOpDone(msg) => {
                    self.photo_wizard_busy = false;
                    self.photo_wizard_log.push(msg.clone());
                    self.photo_wizard_done = Some(msg.clone());
                    self.photo_op_busy = false;
                    self.photo_op_log.push(msg.clone());
                    self.photo_op_done = Some(msg);
                    self.photo_op_done_at = Some(std::time::Instant::now());
                }
                Event::PhotoDeleteDone => {
                    self.photo_sel.clear();
                    self.photo_viewer = None;
                    // Downloads/deletes changed the local folder too:
                    // force a rescan next time Local Library is shown.
                    self.local_photos_dir = PathBuf::new();
                    let state =
                        crate::gui::settings::effective_state_dir(&self.settings);
                    self.send_cmd(crate::gui::worker::Cmd::PhotoAlbumsList { state, force: false });
                    let path = self.photo_path.clone();
                    self.send_cmd(crate::gui::worker::Cmd::ListPhotos { path });
                }
                Event::PhotoSyncPlanReady(plan) => {
                    // Default: unambiguous probable matches ticked
                    // (same photo); ambiguous ones unticked -
                    // the user decides before anything copies.
                    self.photo_wizard_probable_ok = plan
                        .probable
                        .iter()
                        .filter(|c| !c.ambiguous)
                        .map(|c| format!("{}|{}", c.local.display(), c.phone_remote))
                        .collect();
                    self.photo_wizard_plan = Some(plan);
                    self.photo_wizard_busy = false;
                }
                Event::PhotoFull { photo_path, bytes } => {
                    // HEIC originals fail to decode here; the viewer
                    // then falls back to the cached JPEG preview.
                    if let Ok(img) = image::load_from_memory(&bytes) {
                        let rgba = img.thumbnail(1600, 1600).to_rgba8();
                        let size = [rgba.width() as usize, rgba.height() as usize];
                        let pixels =
                            egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                        let tex = ctx.load_texture(
                            format!("photo-full-{photo_path}"),
                            pixels,
                            egui::TextureOptions::LINEAR,
                        );
                        self.photo_full.insert(photo_path, tex);
                    }
                }
                Event::PhotoThumb { photo_path, bytes } => {
                    if let Ok(img) = image::load_from_memory(&bytes) {
                        let rgba = img.to_rgba8();
                        let size = [rgba.width() as usize, rgba.height() as usize];
                        let pixels =
                            egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                        let tex = ctx.load_texture(
                            format!("photo-thumb-{photo_path}"),
                            pixels,
                            egui::TextureOptions::LINEAR,
                        );
                        self.photo_thumbs.insert(photo_path, tex);
                    }
                }
                Event::DeviceCheck(v) => {
                    self.device_check = Some(v);
                    self.device_check_loading = false;
                }
                Event::PlanPreview(summary) => {
                    self.plan_summary = Some(summary);
                    self.plan_loading = false;
                }
                Event::Message(m) => {
                    if m.contains("device check failed") {
                        self.device_check_loading = false;
                    }
                    self.status = m.clone();
                    if self.photo_wizard_step == 3 {
                        self.photo_wizard_log.push(m.clone());
                        if self.photo_wizard_log.len() > 60 {
                            self.photo_wizard_log.remove(0);
                        }
                    }
                    if self.contacts_wizard_step == 3 {
                        self.contacts_wizard_log.push(m.clone());
                        if self.contacts_wizard_log.len() > 60 {
                            self.contacts_wizard_log.remove(0);
                        }
                        if m.contains("failed") {
                            self.contacts_wizard_busy = false;
                            self.contacts_wizard_done = Some(m.clone());
                            self.contacts_wizard_queue.clear();
                        }
                    }
                    if self.photo_op_busy && self.photo_wizard_step != 3 {
                        self.photo_op_log.push(m.clone());
                        if self.photo_op_log.len() > 60 {
                            self.photo_op_log.remove(0);
                        }
                    }
                    if let Some(p) = self.sync_progress.as_mut() {
                        if p.result.is_none() {
                            p.log.push(m);
                            if p.log.len() > 60 {
                                p.log.remove(0);
                            }
                        }
                    }
                }
                Event::Online(card) => {
                    let was_connected = self.connected;
                    self.connected = card.is_some();
                    if let Some(card) = card {
                        let name = card.name.clone();
                        self.device_card = Some(card);
                        self.status = format!("connected · {name}");
                        if !was_connected {
                            // (Re)connected: (re)load the catalogue so
                            // phone-side changes made while away
                            // (playlists added/removed, tracks) show up.
                            self.send_cmd(Cmd::Catalog);
                        }
                    } else {
                        self.device_card = None;
                        self.status = "disconnected".into();
                    }
                }
                Event::CatalogLoaded(cat) => {
                    self.artwork_requested.clear();
                    // Phone-playlist indexes may shift on reload.
                    self.selected_phone_playlist = None;
                    self.catalog = Some(Arc::new(cat));
                    if self.pending_playlist_push {
                        self.pending_playlist_push = false;
                        // Rescan local matches against the fresh
                        // catalogue so newly-synced tracks resolve.
                        self.ensure_local_scan();
                        let _ = self.push_user_playlists();
                    }
                }
                Event::Artwork {
                    album_sync_id,
                    bytes,
                } => {
                    if let Ok(img) = image::load_from_memory(&bytes) {
                        let rgba = img.to_rgba8();
                        let size = [rgba.width() as usize, rgba.height() as usize];
                        let pixels =
                            egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                        let tex = ctx.load_texture(
                            format!("album-art-{album_sync_id}"),
                            pixels,
                            egui::TextureOptions::LINEAR,
                        );
                        self.artwork.insert(album_sync_id, tex);
                    }
                }
                Event::Exported(path) => {
                    self.status = format!("exported -> {path}");
                }
                Event::MusicProgress(p) => {
                    if self.plan_loading {
                        self.plan_progress_label = p.detail.clone();
                        self.plan_progress_current = p.current;
                        self.plan_progress_total = p.total;
                    }
                    if let Some(sp) = self.sync_progress.as_mut() {
                        if sp.result.is_none() {
                            let phase_changed = sp.progress_phase != p.phase;
                            sp.progress_current = p.current;
                            sp.progress_total = p.total;
                            sp.progress_label = p.detail.clone();
                            sp.progress_phase = p.phase.to_string();
                            if phase_changed {
                                sp.log.push(p.detail);
                                if sp.log.len() > 60 {
                                    sp.log.remove(0);
                                }
                            }
                        }
                    }
                }
                Event::MusicImportDone(msg) => {
                    self.status = msg.clone();
                    self.sync_cancel = None;
                    let lower = msg.to_lowercase();
                    let failed = lower.contains("failed") || lower.contains("blocked");
                    let push_after = match self.sync_progress.as_ref() {
                        Some(p) => {
                            !failed
                                && p.dir != crate::gui::settings::SyncDirection::PhoneToLocal
                        }
                        None => false,
                    };
                    if let Some(p) = self.sync_progress.as_mut() {
                        p.failed = failed;
                        if p.log.last() != Some(&msg) {
                            p.log.push(msg.clone());
                        }
                        p.finished = Some(p.started.elapsed());
                        p.result = Some(msg);
                        p.open = true;
                    }
                    if push_after {
                        // Reload first: playlist tracks added by this
                        // sync have no sync_id in the pre-sync catalogue.
                        self.pending_playlist_push = true;
                        if let Some(p) = self.sync_progress.as_mut() {
                            p.log.push(
                                "reloading library, then sending playlists…".into(),
                            );
                        }
                        self.send_cmd(Cmd::Catalog);
                    }
                }
                Event::MusicPlaylistsDone(msg) => {
                    self.status = msg.clone();
                    if let Some(p) = self.sync_progress.as_mut() {
                        if p.log.last() != Some(&msg) {
                            p.log.push(msg);
                        }
                    }
                    // Reflect the pushed playlists without a restart.
                    self.send_cmd(Cmd::Catalog);
                }
            }
        }
        if let Some((w, h, bytes, index)) = pending_frame {
            if (w as usize) * (h as usize) * 3 == bytes.len() {
                let mut rgba = Vec::with_capacity(bytes.len() / 3 * 4);
                for px in bytes.chunks_exact(3) {
                    rgba.extend_from_slice(px);
                    rgba.push(255);
                }
                let img = eframe::egui::ColorImage::from_rgba_unmultiplied(
                    [w as usize, h as usize],
                    &rgba,
                );
                match &mut self.video_tex {
                    Some(tex) => tex.set(img, eframe::egui::TextureOptions::LINEAR),
                    None => {
                        self.video_tex = Some(ctx.load_texture(
                            "video-frame",
                            img,
                            eframe::egui::TextureOptions::LINEAR,
                        ));
                    }
                }
                self.video_w = w;
                self.video_h = h;
                if self.video_fps > 0.0 {
                    self.video_pos = index as f64 / self.video_fps;
                }
            }
        }
        if self.video_audio_done && self.video_audio_sink.is_some() {
            let empty = self.video_audio_buf.lock().unwrap().is_empty();
            if empty {
                // Audio EOF and buffered samples drained: drop sink
                // and stream so silence doesn't hold the output device
                // (a held stream keeps Plasma's speaker badge lit).
                self.video_audio_sink = None;
                self.video_audio_stream = None;
                self.video_audio_done = false;
            }
        }
        if had_events {
            // Worker events arrive off the UI thread; without this the grid
            // would only refresh on the next mouse/key event.
            ctx.request_repaint();
        }
    }
}

impl eframe::App for FilesApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.booted {
            self.booted = true;
            self.action_connect();
        }
        self.drain_events(ctx);
        if self.section != Section::Photos && self.video_source.is_some() {
            crate::gui::sections::photos_overlays::stop_video(self);
        }

        if self.section == Section::Photos && !self.photos_loaded && self.connected {
            let due = self
                .dcim_last_try
                .map(|t| t.elapsed() >= std::time::Duration::from_secs(3))
                .unwrap_or(true);
            if due {
                self.dcim_last_try = Some(std::time::Instant::now());
                self.photos_loaded = true;
                let path = self.photo_path.clone();
                self.nav_photos(path);
                if !self.photo_albums_requested {
                    self.photo_albums_requested = true;
                    self.photo_op_start("Loading phone albums…");
                    let state = settings::effective_state_dir(&self.settings);
                    self.send_cmd(worker::Cmd::PhotoAlbumsList { state, force: false });
                }
            }
        }

        if self.section == Section::Files && !self.files_loaded && self.connected {
            self.files_loaded = true;
            let path = self.current_path.clone();
            self.action_ls(path);
        }

        egui::SidePanel::left("rail")
            .exact_width(220.0)
            .resizable(false)
            .frame(
                egui::Frame::none()
                    .fill(theme::RAIL_BG)
                    .inner_margin(egui::Margin::symmetric(14.0, 16.0)),
            )
            .show(ctx, |ui| rail::rail(self, ui));

        if !self.settings.inspector_hidden {
            egui::SidePanel::right("inspector")
                .exact_width(300.0)
                .resizable(false)
                .frame(
                    egui::Frame::none()
                        .fill(theme::RAIL_BG)
                        .inner_margin(egui::Margin::symmetric(16.0, 18.0)),
                )
                .show(ctx, |ui| {
                    if let Some(cmd) = inspector::inspector(self, ui) {
                        self.send_cmd(cmd);
                    }
                });
        }

        // Player bar pinned to the bottom (Music only; hidden only
        // in the wizard flow, where the step panels own the space).
        if self.section == Section::Music && self.music_view != MusicView::Wizard {
            egui::TopBottomPanel::bottom("player")
                .frame(
                    egui::Frame::none()
                        .fill(theme::RAIL_BG)
                        .stroke(egui::Stroke::new(1.0, theme::BORDER))
                        .inner_margin(egui::Margin::symmetric(14.0, 8.0)),
                )
                .show(ctx, |ui| music_player::player_bar(self, ui));
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(theme::BG)
                    .inner_margin(egui::Margin::symmetric(30.0, 24.0)),
            )
            .show(ctx, |ui| {
                tabbar::tab_bar(self, ui);
                ui.add_space(22.0);
                let cmd = match self.section {
                    Section::Music => sections::music::music_ui(self, ui),
                    Section::Photos => sections::photos::photos_ui(self, ui),
                    Section::Contacts => sections::contacts::contacts_ui(self, ui),
                    Section::Files => sections::files::files_ui(self, ui),
                    Section::Backup => {
                        theme::h1(ui, "iPhone backup");
                        ui.add_space(6.0);
                        theme::meta(
                            ui,
                            "Coming next. Full iPhone backup to this Linux machine — no iTunes required.",
                        );
                        None
                    }
                    Section::Settings => {
                        settings::settings_ui(self, ui);
                        None
                    }
                };
                if let Some(cmd) = cmd {
                    self.send_cmd(cmd);
                }
            });

        // (sync progress renders in-panel via sections::music::progress::panel)
        if self.plan_loading || self.photo_op_busy || self.playlist_drop_flash.is_some() || sections::music::progress::needs_repaint(self) {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }

        // Destructive-action confirmation (remove tracks from phone).
        if let Some(n) = self.confirm_remove_tracks.as_ref().map(|v| v.len()) {
            let body = format!(
                "Remove {n} track(s) from the iPhone?\n\nThey are deleted from the phone library and any playlists. Local files stay."
            );
            match danger_confirm(ctx, "Remove from iPhone?", &body) {
                Some(true) => {
                    if let Some(ids) = self.confirm_remove_tracks.take() {
                        self.remove_tracks_from_phone(&ids);
                    }
                }
                Some(false) => {
                    self.confirm_remove_tracks = None;
                }
                None => {}
            }
        }

        // Destructive-action confirmation (delete photos from phone).
        if let Some(n) = self.confirm_remove_photos.as_ref().map(|v| v.len()) {
            let body = format!(
                "Remove {n} photo(s) from the iPhone?\n\nThey are deleted from the phone library and any albums. This can't be undone."
            );
            match danger_confirm(ctx, "Remove from iPhone?", &body) {
                Some(true) => {
                    if let Some(paths) = self.confirm_remove_photos.take() {
                        let state =
                            crate::gui::settings::effective_state_dir(&self.settings);
                        self.photo_op_start("Removing photos from phone…");
                        self.send_cmd(crate::gui::worker::Cmd::PhotoDelete {
                            state,
                            paths,
                        });
                        self.status = "removing photos…".into();
                    }
                }
                Some(false) => {
                    self.confirm_remove_photos = None;
                }
                None => {}
            }
        }

        // Handle at the top of the inspector boundary: hides/shows
        // the whole right sidebar.
        // (Areas anchor to the available/central rect, whose right
        // edge IS the inspector boundary when visible, and the window
        // edge when hidden.)
        let toggle_offset = if self.settings.inspector_hidden {
            -10.0
        } else {
            2.0
        };
        egui::Area::new("inspector_toggle")
            .anchor(
                egui::Align2::RIGHT_TOP,
                egui::Vec2::new(toggle_offset, 10.0),
            )
            .show(ctx, |ui| {
                let (label, tip) = if self.settings.inspector_hidden {
                    ("«", "Show sidebar")
                } else {
                    ("»", "Hide sidebar")
                };
                let btn = egui::Button::new(
                    egui::RichText::new(label)
                        .size(14.0)
                        .strong()
                        .color(egui::Color32::WHITE),
                )
                .fill(theme::ACCENT)
                .stroke(egui::Stroke::new(1.0, theme::ACCENT_EDGE));
                if ui.add(btn).on_hover_text(tip).clicked() {
                    self.settings.inspector_hidden = !self.settings.inspector_hidden;
                    let _ = self.settings.save();
                }
            });

        // Floating label while dragging songs to a playlist.
        if let Some(paths) = &self.drag_payload {
            if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                let label = format!(
                    "{} song{} → playlist",
                    paths.len(),
                    if paths.len() == 1 { "" } else { "s" }
                );
                egui::Area::new("song_drag_label")
                    .fixed_pos(pos + egui::Vec2::new(14.0, 14.0))
                    .show(ctx, |ui| {
                        egui::Frame::none()
                            .fill(theme::ACCENT)
                            .rounding(egui::Rounding::same(6.0))
                            .inner_margin(egui::Margin::symmetric(8.0, 4.0))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(label)
                                        .size(11.0)
                                        .color(egui::Color32::WHITE),
                                );
                            });
                    });
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Cmd::Quit);
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn default_export_dir(rel: &str) -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|h| h.join(rel))
        .unwrap_or_else(|| PathBuf::from("/tmp/iphonemagic-export"))
}

/// GUI entry point — blocks until window closes.
pub fn run_gui() -> anyhow::Result<()> {
    let mut opts = eframe::NativeOptions::default();
    opts.initial_window_size = Some(egui::vec2(1360.0, 860.0));
    opts.min_window_size = Some(egui::vec2(980.0, 620.0));
    opts.decorated = true;
    // Window/taskbar icon (X11 _NET_WM_ICON, alt-tab, KDE taskbar).
    opts.icon_data = eframe::IconData::try_from_png_bytes(
        include_bytes!("../../assets/iphonemagic.png"),
    )
    .ok();
    // Wayland app_id: must match the .desktop file name
    // (iphonemagic.desktop, Icon=iphonemagic) for KDE grouping/icon.
    #[cfg(target_os = "linux")]
    {
        opts.app_id = Some("iphonemagic".to_string());
    }
    eframe::run_native(
        "iPhoneMagic",
        opts,
        Box::new(|cc| Box::new(FilesApp::new(cc))),
    )
    .map_err(|e| anyhow::anyhow!("eframe: {e}"))
}
