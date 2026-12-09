//! # Settings (native egui, no webview)
//!
//! Persistent user settings for this app. Settings come **first**; the rest of
//! the GUI and music write-back read from here. Stored as JSON in the app's
//! config directory. Nothing here is a secret; device writes remain explicit.
//!
//! NOTE: rendered but not visually verified in this environment; systemd,
//! usbmuxd and schema checks are reported as status, not performed here.

use eframe::egui::{self, Color32, RichText, Ui};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use super::icons::{self, Icon};
use super::theme;

mod contacts;
pub use contacts::ContactsSource;
pub(crate) use contacts::resolved_contacts_book;

/// Per-card accent tints for the header badge; keeps the page dark but gives
/// each area a recognisable colour cue.
const TINT_MUSIC: Color32 = Color32::from_rgb(0xff, 0x5a, 0x79);
const TINT_PHOTOS: Color32 = Color32::from_rgb(0x5a, 0xc8, 0xfa);
const TINT_CONTACTS: Color32 = Color32::from_rgb(0x34, 0xc7, 0x59);
const TINT_SAFETY: Color32 = Color32::from_rgb(0xf6, 0xad, 0x55);

/// Sync direction shared by photos + contacts.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
pub enum SyncDirection {
    #[default]
    TwoWay,
    PhoneToLocal,
    LocalToPhone,
}

impl SyncDirection {
    pub fn label(self) -> &'static str {
        match self {
            SyncDirection::TwoWay => "Two-way",
            SyncDirection::PhoneToLocal => "One-way: device to computer",
            SyncDirection::LocalToPhone => "One-way: computer to device",
        }
    }
}

/// A user-created local playlist (file paths into the music folder).
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct UserPlaylist {
    pub name: String,
    pub paths: Vec<PathBuf>,
}

/// Persistent settings. Additive/safe defaults; nothing is deleted.
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Settings {
    /// Local music directory to sync to the phone (rustunes `source`).
    pub music_dir: PathBuf,
    /// rustunes host name shown on the phone.
    pub rustunes_host_name: String,
    /// usbmuxd socket path; empty = system default.
    pub usbmuxd_socket: String,
    /// Device UDID; empty = first USB device.
    pub udid: String,
    /// rustunes writable state dir (snapshot/journal); empty = app data dir.
    pub state_dir: PathBuf,
    /// ffmpeg executable path; empty = `ffmpeg` on PATH.
    pub ffmpeg_path: String,
    /// Local photos directory.
    pub photos_dir: PathBuf,
    /// Folder phone-photo pulls land in ("Import folder" in the
    /// inspector); empty = `$HOME/Pictures/iPhoneMagic-import`.
    #[serde(default)]
    pub photo_export_dir: PathBuf,
    pub photo_sync_direction: SyncDirection,
    /// Music sync direction (LocalToPhone / PhoneToLocal / TwoWay).
    pub music_sync_direction: SyncDirection,
    pub contacts_source: ContactsSource,
    /// Specific address-book file (Thunderbird `abook.sqlite`, or an exported
    /// vCard/CSV). Empty = auto-pick the first detected book for the source.
    #[serde(default)]
    pub contacts_book: PathBuf,
    pub contacts_direction: SyncDirection,
    /// Import merge policy: Manual reviews name-only matches and
    /// scalar conflicts in the wizard; Auto merges every tier.
    #[serde(default)]
    pub contacts_merge_mode: crate::contacts::MergeMode,
    /// User acknowledges an independent backup + non-critical device.
    pub acknowledged_backup: bool,
    /// Rail library groups collapsed (persisted UI preference).
    #[serde(default)]
    pub collapsed_iphone: bool,
    #[serde(default)]
    pub collapsed_local: bool,
    #[serde(default)]
    pub collapsed_playlists: bool,
    /// Photos rail groups collapsed (persisted UI preference).
    #[serde(default)]
    pub collapsed_photos_phone: bool,
    #[serde(default)]
    pub collapsed_photos_local: bool,
    #[serde(default)]
    pub collapsed_photos_playlists: bool,
    /// Contacts rail address-book list collapsed.
    #[serde(default)]
    pub collapsed_contacts_book: bool,
    /// Inspector rail hidden entirely (persisted UI preference).
    #[serde(default)]
    pub inspector_hidden: bool,
    /// User-created local playlists (smart playlists are derived from
    /// filters, not stored). Device sync pending rustunes verification.
    #[serde(default)]
    pub playlists: Vec<UserPlaylist>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            music_dir: PathBuf::new(),
            rustunes_host_name: "iphonemagic".to_string(),
            usbmuxd_socket: String::new(),
            udid: String::new(),
            state_dir: PathBuf::new(),
            ffmpeg_path: String::new(),
            photos_dir: PathBuf::new(),
            photo_export_dir: PathBuf::new(),
            photo_sync_direction: SyncDirection::TwoWay,
            music_sync_direction: SyncDirection::LocalToPhone,
            contacts_source: ContactsSource::None,
            contacts_book: PathBuf::new(),
            contacts_direction: SyncDirection::TwoWay,
            contacts_merge_mode: crate::contacts::MergeMode::Manual,
            acknowledged_backup: false,
            collapsed_iphone: false,
            collapsed_local: false,
            collapsed_playlists: false,
            collapsed_photos_phone: false,
            collapsed_photos_local: false,
            collapsed_photos_playlists: false,
            collapsed_contacts_book: false,
            inspector_hidden: false,
            playlists: Vec::new(),
        }
    }
}

fn config_root() -> PathBuf {
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(x);
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".config");
    }
    std::env::temp_dir()
}

/// Pre-rename config dir (copytrans-rs). Kept only so existing
/// installs migrate instead of losing settings/state.
fn legacy_config_dir() -> PathBuf {
    config_root().join("copytrans-rs")
}

/// Where settings are persisted.
pub fn settings_path() -> PathBuf {
    config_root().join("iPhoneMagic").join("settings.json")
}

/// Effective rustunes state dir (journal/snapshot). Existing state
/// under the legacy dir keeps being used in place (no copying of
/// potentially large DB state); fresh installs get the new path.
pub fn effective_state_dir(s: &Settings) -> PathBuf {
    if !s.state_dir.as_os_str().is_empty() {
        return s.state_dir.clone();
    }
    let new = config_root().join("iPhoneMagic").join("music-state");
    let legacy = legacy_config_dir().join("music-state");
    if !new.exists() && legacy.exists() {
        legacy
    } else {
        new
    }
}

/// Effective usbmuxd socket for `DeviceConfig::new(_, socket)`.
pub fn effective_usbmuxd_socket(s: &Settings) -> Option<std::ffi::OsString> {
    let t = s.usbmuxd_socket.trim();
    if t.is_empty() { None } else { Some(std::ffi::OsString::from(t)) }
}

impl Settings {
    pub fn load() -> Self {
        let path = settings_path();
        // One-time migration: copy legacy settings.json if the new
        // file does not exist yet (best effort; legacy file stays).
        if !path.exists() {
            let legacy = legacy_config_dir().join("settings.json");
            if legacy.exists() {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::copy(&legacy, &path);
            }
        }
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
            Err(_) => Settings::default(),
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = settings_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into());
        std::fs::write(path, json)
    }

    /// rustunes `DeviceConfig::new(udid, socket)` arguments.
    pub fn udid_opt(&self) -> Option<String> {
        let t = self.udid.trim();
        if t.is_empty() { None } else { Some(t.to_string()) }
    }
}

/// Render the Settings section.
pub fn settings_ui(app: &mut super::FilesApp, ui: &mut Ui) {
    theme::h1(ui, "Settings");
    theme::meta(ui, "Stored locally; device writes stay explicit.");
    ui.add_space(16.0);

    let mut sync_requested = false;

    egui::ScrollArea::vertical().show(ui, |ui| {
        let s = &mut app.settings;

        card(ui, Icon::Music, TINT_MUSIC, "Music", |ui| {
            folder_picker(ui, "Music folder", &mut s.music_dir);
            direction_picker(ui, "Sync direction", &mut s.music_sync_direction);
            // Auto-detected system status (read-only, shown for transparency).
            let ffmpeg_found = !s.ffmpeg_path.is_empty()
                || std::path::Path::new("/usr/bin/ffmpeg").exists();
            let usbmuxd_ok = std::path::Path::new("/var/run/usbmuxd").exists();
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                status_dot(ui, "ffmpeg", ffmpeg_found, "not found");
                status_dot(ui, "usbmuxd", usbmuxd_ok, "not running");
            });
            theme::meta(ui, "Sync is additive — nothing is deleted. Set a music folder and acknowledge backup to enable.");

            let can_sync = s.acknowledged_backup && !s.music_dir.as_os_str().is_empty();
            ui.add_enabled_ui(can_sync, |ui| {
                let label = match s.music_sync_direction {
                    SyncDirection::LocalToPhone => "Sync music to iPhone",
                    SyncDirection::PhoneToLocal => "Export music to Linux",
                    SyncDirection::TwoWay => "Sync music both ways",
                };
                if ui.add_sized([220.0, 30.0], egui::Button::new(label)).clicked() {
                    sync_requested = true;
                }
            });
            if !can_sync {
                theme::meta(ui, "Set a music folder and acknowledge backup to enable sync.");
            }
        });

        ui.add_space(12.0);
        card(ui, Icon::Photos, TINT_PHOTOS, "Photos", |ui| {
            folder_picker(ui, "Local photos directory", &mut s.photos_dir);
            folder_picker(ui, "Phone import folder (blank = local directory)", &mut s.photo_export_dir);
            direction_picker(ui, "Photo sync direction", &mut s.photo_sync_direction);
            theme::meta(ui, "Additive; album create + place-into-album; nothing deleted unless explicit.");
        });

        ui.add_space(12.0);
        card(ui, Icon::Contacts, TINT_CONTACTS, "Contacts", |ui| {
            contacts::contacts_source_picker(ui, s);
            direction_picker(ui, "Contact sync direction", &mut s.contacts_direction);
            merge_mode_picker(ui, &mut s.contacts_merge_mode);
            theme::meta(ui, "Phone-side deletions are never automatic. Address-book apps e.g. Thunderbird / Mailcraft; read-only into local, explicit apply.");
        });

        ui.add_space(12.0);
        card(ui, Icon::Shield, TINT_SAFETY, "Safety", |ui| {
            ui.checkbox(
                &mut s.acknowledged_backup,
                "I have an independent backup and will test on non-critical data",
            );
            theme::meta(ui, "Sync is additive / nothing deleted unless explicit. usbmuxd + packaging are set up at install time (.deb); this app does not enable system services itself.");
            theme::meta(ui, &format!("Settings file: {}", settings_path().display()));
        });

        ui.add_space(16.0);
        if ui.add_sized([160.0, 32.0], egui::Button::new("Save settings")).clicked() {
            match s.save() {
                Ok(()) => app.status = "settings saved".into(),
                Err(e) => app.status = format!("save failed: {e}"),
            }
        }
    });

    if sync_requested {
        let dir = app.settings.music_sync_direction;
        super::sections::music::progress::launch(app, dir, None, None, None, Vec::new(), Vec::new());
    }
}


fn card(
    ui: &mut Ui,
    icon: Icon,
    tint: Color32,
    title: &str,
    add: impl FnOnce(&mut Ui),
) {
    egui::Frame::none()
        .fill(theme::RAIL_BG)
        .rounding(egui::Rounding::same(12.0))
        .inner_margin(egui::Margin::symmetric(18.0, 16.0))
        .show(ui, |ui| {
            // Uniform card width: `Frame` otherwise shrink-wraps to the widest
            // child. Cap both min and max so long hint paragraphs wrap at the
            // same column width and no card (e.g. Safety) can grow wider.
            let w = ui.available_width().min(620.0);
            ui.set_min_width(w);
            ui.set_max_width(w);
            ui.horizontal(|ui| {
                // Coloured icon badge: a dark tinted tile with a line icon.
                let (rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(30.0), egui::Sense::hover());
                if ui.is_rect_visible(rect) {
                    ui.painter().rect_filled(
                        rect,
                        egui::Rounding::same(9.0),
                        tint.gamma_multiply(0.18),
                    );
                    icons::paint(ui.painter(), rect.shrink(7.0), icon, tint);
                }
                ui.add_space(2.0);
                theme::h1(ui, title);
            });
            ui.add_space(8.0);
            add(ui);
        });
}

/// Small coloured dot + label. Avoids `✓`/`✗`, which are not in egui's
/// default font and render as empty boxes.
fn status_dot(ui: &mut Ui, name: &str, ok: bool, problem: &str) {
    let (color, text) = if ok {
        (theme::OK, format!("{name} ready"))
    } else {
        (theme::ERR, format!("{name} {problem}"))
    };
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::new(8.0, 8.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
    ui.label(RichText::new(text).size(12.0).color(theme::TEXT_MUTED));
}

fn folder_picker(ui: &mut Ui, label: &str, value: &mut PathBuf) {
    ui.label(RichText::new(label).size(12.0).color(theme::TEXT_DIM));
    ui.horizontal(|ui| {
        // Show the current path (or "not set") and a "Browse…" button that
        // opens the native OS directory chooser via `rfd`.
        let display = if value.as_os_str().is_empty() {
            "not set".to_string()
        } else {
            value.display().to_string()
        };
        ui.label(display);
        if ui.button("Browse…").clicked() {
            let dialog = rfd::FileDialog::new().set_title("Choose directory");
            let start = value.as_os_str();
            let dialog = if start.is_empty() {
                dialog
            } else {
                dialog.set_directory(start)
            };
            if let Some(picked) = dialog.pick_folder() {
                *value = picked;
            }
        }
    });
    ui.add_space(6.0);
}

fn merge_mode_picker(ui: &mut Ui, mode: &mut crate::contacts::MergeMode) {
    use crate::contacts::MergeMode;
    ui.label(RichText::new("Merge mode").size(12.0).color(theme::TEXT_DIM));
    let current = match mode {
        MergeMode::Manual => "Manual merge (review conflicts)",
        MergeMode::Auto => "Auto merge",
    };
    egui::ComboBox::from_id_source("contacts_merge_mode")
        .selected_text(current)
        .show_ui(ui, |ui| {
            ui.set_min_width(ui.available_width().max(240.0));
            ui.selectable_value(mode, MergeMode::Manual, "Manual merge (review conflicts)");
            ui.selectable_value(mode, MergeMode::Auto, "Auto merge");
        });
    theme::meta(
        ui,
        "Manual: shared email/phone/UID merge automatically (duplicates skipped); name-only matches and differing fields wait for wizard review. Auto: every match merges.",
    );
    ui.add_space(6.0);
}

fn direction_picker(ui: &mut Ui, label: &str, dir: &mut SyncDirection) {
    ui.label(RichText::new(label).size(12.0).color(theme::TEXT_DIM));
    let opts: [SyncDirection; 3] = [SyncDirection::TwoWay, SyncDirection::PhoneToLocal, SyncDirection::LocalToPhone];
    egui::ComboBox::from_id_source(label)
        .selected_text(dir.label())
        .show_ui(ui, |ui| {
            ui.set_min_width(ui.available_width().max(240.0));
            for opt in opts {
                ui.selectable_value(dir, opt, opt.label());
            }
        });
    ui.add_space(6.0);
}

