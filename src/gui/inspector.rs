//! # Right inspector rail
//!
//! Context panel whose meaning changes per section: library + selected track
//! for music, file detail for photos/files, and a short note for contacts.
//! This is the prototype's "Up next / Activity / Contact card" rail, made
//! functional rather than decorative.

use std::path::PathBuf;

use eframe::egui::{
    self, Align2, FontId, Pos2, RichText, Rounding, ScrollArea, Sense, TextEdit, Ui, Vec2,
};

use super::icons::{self, Icon};
use super::sections::music_helpers::{fmt_ms, rating_stars};
use super::worker::Cmd;
use super::{theme, FilesApp, MusicView, Section};

pub fn inspector(app: &mut FilesApp, ui: &mut Ui) -> Option<Cmd> {
    let mut pending = None;
    ScrollArea::vertical()
        .id_source("inspector")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(258.0));
            match app.section {
                Section::Music => pending = music_inspector(app, ui),
                Section::Photos => pending = photos_inspector(app, ui),
                Section::Files => pending = files_inspector(app, ui),
                Section::Contacts => contacts_inspector(ui),
                Section::Backup => contacts_note(ui, "Backup", "Coming next — iPhone backup to Linux."),
                Section::Settings => contacts_note(ui, "Settings", "Settings and app options."),
            }
        });
    pending
}

// ---------------------------------------------------------------------------
// Music
// ---------------------------------------------------------------------------

/// Highly-visible single-line path field: body-text colour on the
/// pill background (the default theme rendered these near-invisible).
fn path_field(ui: &mut Ui, value: &mut String) -> egui::Response {
    ui.add(
        TextEdit::singleline(value)
            .desired_width(f32::INFINITY)
            .text_color(theme::TEXT_BODY),
    )
}


fn music_inspector(app: &mut FilesApp, ui: &mut Ui) -> Option<Cmd> {
    let mut pending = None;
    theme::section_label(ui, "Library");

    let (tracks, albums, artists, version) = match app.catalog.as_ref() {
        Some(c) => (
            c.tracks.len(),
            c.albums.len(),
            c.artists.len(),
            Some(c.db_user_version),
        ),
        None => (0, 0, 0, None),
    };

    ui.label(
        RichText::new(tracks.to_string())
            .size(30.0)
            .strong()
            .color(theme::TEXT),
    );
    theme::meta(ui, "tracks on device");
    ui.add_space(10.0);
    kv(ui, "albums", &albums.to_string());
    kv(ui, "artists", &artists.to_string());
    if let Some(v) = version {
        kv(ui, "db version", &v.to_string());
    }
    ui.add_space(12.0);

    if icons::icon_button(ui, Icon::Refresh, "Reload library").clicked() {
        app.status = "fetching library…".into();
        pending = Some(Cmd::Catalog);
    }

    // Selected track card
    let selected = app
        .selected_track
        .and_then(|id| {
            app.catalog
                .as_ref()
                .and_then(|c| c.tracks.iter().find(|t| t.sync_id == id))
        })
        .cloned();
    ui.add_space(18.0);

    // Multi-selection bulk actions (checkboxes / Select all / ctrl-click).
    if app.music_view == MusicView::Local && app.selected_local_many.len() > 1 {
        local_selection_card(app, ui);
        ui.add_space(18.0);
    }
    if app.music_view != MusicView::Local && app.selected_tracks.len() > 1 {
        phone_selection_card(app, ui);
        ui.add_space(18.0);
    }

    if app.music_view == MusicView::Local {
        local_file_card(app, ui);
    } else if let Some(t) = selected {
        theme::section_label(ui, "Selected track");
        ui.add_space(6.0);
        let w = ui.available_width().min(240.0);
        let album_id = app.catalog.as_ref().and_then(|c| {
            c.albums
                .iter()
                .find(|a| a.name == t.album && a.artist_name == t.artist)
                .map(|a| a.sync_id)
        });
        let tex = album_id.and_then(|id| app.artwork.get(&id)).cloned();
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(w), Sense::hover());
        if ui.is_rect_visible(rect) {
            match tex {
                Some(tex) => {
                    theme::paint_texture(ui.painter(), rect, &tex, Rounding::same(10.0))
                }
                None => theme::paint_art(
                    ui.painter(),
                    rect,
                    &format!("{}|{}", t.album, t.artist),
                    Rounding::same(10.0),
                ),
            }
        }
        ui.add_space(10.0);
        ui.label(
            RichText::new(&t.title)
                .size(15.0)
                .strong()
                .color(theme::TEXT),
        );
        ui.label(RichText::new(&t.artist).size(12.0).color(theme::TEXT_DIM));
        ui.label(
            RichText::new(format!(
                "{} · {} · track {}/{}",
                t.album,
                t.year,
                t.track_number,
                t.track_count
            ))
            .size(11.0)
            .color(theme::TEXT_FAINT),
        );
        let matched_path = app
            .catalog
            .as_ref()
            .and_then(|c| c.tracks.iter().position(|x| x.sync_id == t.sync_id))
            .and_then(|i| app.local_path_for_track(i).map(|lp| lp.to_path_buf()));
        if let Some(p) = &matched_path {
            add_to_playlist_buttons(app, ui, p);
        }
        ui.add_space(10.0);
        kv(ui, "length", &fmt_ms(t.total_time_ms));
        kv(ui, "plays", &t.playback.play_count_user.to_string());
        kv(ui, "skips", &t.playback.skip_count_user.to_string());
        kv(ui, "size", &theme::fmt_bytes(t.file_size));
        kv(ui, "sync_id", &t.sync_id.to_string());
        ui.add_space(6.0);
        ui.label(
            RichText::new(rating_stars(t.playback.user_rating))
                .size(13.0)
                .color(theme::STAR),
        );
        if let Some(path) = t.afc_path.as_deref() {
            ui.add_space(4.0);
            ui.label(
                RichText::new(theme::clip(path, 46))
                    .monospace()
                    .size(10.0)
                    .color(theme::TEXT_FAINT),
            )
            .on_hover_text(path);
        }
        // Local-folder presence (best-effort title match from the scan).
        let local_path = app
            .catalog
            .as_ref()
            .and_then(|c| c.tracks.iter().position(|x| x.sync_id == t.sync_id))
            .and_then(|i| app.local_path_for_track(i).map(|p| p.to_path_buf()));
        match (&local_path, &app.local_scan) {
            (Some(p), _) => {
                ui.add_space(4.0);
                kv(ui, "this computer", "in music folder");
                let s = p.display().to_string();
                ui.label(
                    RichText::new(theme::clip(&s, 46))
                        .monospace()
                        .size(10.0)
                        .color(theme::TEXT_FAINT),
                )
                .on_hover_text(&s);
            }
            (None, Some(_)) => {
                ui.add_space(4.0);
                kv(ui, "this computer", "not in music folder");
            }
            _ => {}
        }
        if matched_path.is_none() {
            if let Some(remote) = t.afc_path.as_deref() {
                ui.add_space(10.0);
                if ui
                    .add(
                        egui::Button::new("▶ Preview track")
                            .min_size(Vec2::new(ui.available_width(), 28.0)),
                    )
                    .clicked()
                {
                    app.preview_phone_track(t.sync_id, remote);
                }
                theme::meta(ui, "Downloads to a local cache, then plays here.");
            }
        }
        ui.add_space(10.0);
        if ui
            .add(
                egui::Button::new("Remove from iPhone…")
                    .min_size(Vec2::new(ui.available_width(), 28.0)),
            )
            .clicked()
        {
            app.confirm_remove_tracks = Some(vec![t.sync_id]);
        }
        theme::meta(ui, "Deletes the track from the phone (local file stays).");
    } else {
        theme::section_label(ui, "Selection");
        theme::meta(ui, "Click a row to inspect a track.");
    }

    pending
}

/// Per-playlist bulk-add buttons for a multi-selection.
fn add_many_buttons(app: &mut FilesApp, ui: &mut Ui, paths: &[PathBuf]) {
    if app.settings.playlists.is_empty() || paths.is_empty() {
        return;
    }
    for i in 0..app.settings.playlists.len() {
        let name = app.settings.playlists[i].name.clone();
        let fresh = paths
            .iter()
            .filter(|p| !app.settings.playlists[i].paths.contains(p))
            .count();
        if ui
            .add_enabled(
                fresh > 0,
                egui::Button::new(format!("+ Add {fresh} to {name}"))
                    .min_size(Vec2::new(ui.available_width(), 26.0)),
            )
            .clicked()
        {
            app.add_files_to_playlist(i, paths);
        }
        ui.add_space(4.0);
    }
}

/// Phone-library multi-selection card: add the selected tracks (that
/// exist locally) to a playlist.
fn phone_selection_card(app: &mut FilesApp, ui: &mut Ui) {
    let n = app.selected_tracks.len();
    theme::section_label(ui, &format!("Selection · {n} tracks"));
    ui.add_space(6.0);
    let paths: Vec<PathBuf> = app
        .catalog
        .as_ref()
        .map(|c| {
            app.selected_tracks
                .iter()
                .filter_map(|id| c.tracks.iter().position(|x| x.sync_id == *id))
                .filter_map(|i| app.local_path_for_track(i).map(|p| p.to_path_buf()))
                .collect()
        })
        .unwrap_or_default();
    if paths.is_empty() {
        theme::meta(
            ui,
            "None of the selected tracks are in your local music folder, so they can't be added to a local playlist yet.",
        );
    } else {
        add_many_buttons(app, ui, &paths);
    }
    if ui
        .add_sized(
            [ui.available_width(), 28.0],
            egui::Button::new(format!("Remove {n} from iPhone…")),
        )
        .clicked()
    {
        app.confirm_remove_tracks = Some(app.selected_tracks.iter().copied().collect());
    }
    ui.add_space(4.0);
    if ui.button("Clear selection").clicked() {
        app.selected_tracks.clear();
    }
}

/// Local-library multi-selection card: add to a playlist and/or send
/// the selected files to the phone (subset sync).
fn local_selection_card(app: &mut FilesApp, ui: &mut Ui) {
    let n = app.selected_local_many.len();
    theme::section_label(ui, &format!("Selection · {n} songs"));
    ui.add_space(6.0);
    let mut paths: Vec<PathBuf> = app.selected_local_many.iter().cloned().collect();
    paths.sort();
    add_many_buttons(app, ui, &paths);
    let can_send = !app.settings.music_dir.as_os_str().is_empty()
        && app.settings.acknowledged_backup
        && !crate::gui::sections::music::progress::is_running(app);
    if ui
        .add_enabled(
            can_send,
            egui::Button::new(format!("Send {n} to iPhone"))
                .min_size(Vec2::new(ui.available_width(), 28.0)),
        )
        .clicked()
    {
        crate::gui::sections::music::progress::launch(
            app,
            crate::gui::settings::SyncDirection::LocalToPhone,
            Some(paths.len()),
            None,
            Some(paths.clone()),
            Vec::new(),
            Vec::new(),
        );
    }
    if !can_send {
        theme::meta(
            ui,
            "To send: set a music folder and acknowledge backup in Settings (the sync wizard can also send everything).",
        );
    }
    if ui.button("Clear selection").clicked() {
        app.selected_local_many.clear();
    }
}

/// "+ Playlist" buttons for a local file path (no-op without playlists).
fn add_to_playlist_buttons(app: &mut FilesApp, ui: &mut Ui, path: &std::path::Path) {
    if app.settings.playlists.is_empty() {
        return;
    }
    ui.add_space(10.0);
    theme::section_label(ui, "Add to playlist");
    ui.add_space(4.0);
    for i in 0..app.settings.playlists.len() {
        let name = app.settings.playlists[i].name.clone();
        let already = app.settings.playlists[i].paths.contains(&path.to_path_buf());
        ui.add_enabled_ui(!already, |ui| {
            if ui
                .add_sized(
                    [ui.available_width(), 26.0],
                    egui::Button::new(if already {
                        format!("{name} · added")
                    } else {
                        format!("+ {name}")
                    }),
                )
                .clicked()
            {
                if let Some(pl) = app.settings.playlists.get_mut(i) {
                    pl.paths.push(path.to_path_buf());
                }
                let _ = app.settings.save();
                app.status = format!("added to {name}");
            }
        });
    }
}

/// Local-library selection card: tag-derived identity + phone match.
fn local_file_card(app: &mut FilesApp, ui: &mut Ui) {
    theme::section_label(ui, "Selected file");
    let Some(scan) = &app.local_scan else {
        theme::meta(ui, "No local folder scanned.");
        return;
    };
    let Some(sel) = app.selected_local.clone() else {
        theme::meta(ui, "Click a row to inspect a file.");
        return;
    };
    let Some(f) = scan.files.iter().find(|x| x.path == sel).cloned() else {
        theme::meta(ui, "File no longer in the scan.");
        return;
    };
    let title = crate::gui::sections::music::local::file_title(&f);
    let artist = crate::gui::sections::music::local::file_artist(&f);
    let album = crate::gui::sections::music::local::file_album(&f, &scan.dir);
    let on_phone = scan
        .matched_local
        .iter()
        .position(|p| p.as_deref() == Some(f.path.as_path()))
        .and_then(|i| {
            app.catalog
                .as_ref()
                .and_then(|c| c.tracks.get(i))
                .map(|t| t.title.clone())
        });

    ui.add_space(6.0);
    let w = ui.available_width().min(240.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(w), Sense::hover());
    if ui.is_rect_visible(rect) {
        theme::paint_art(
            ui.painter(),
            rect,
            &format!("{album}|{artist}"),
            Rounding::same(10.0),
        );
    }
    ui.add_space(10.0);
    ui.label(RichText::new(&title).size(15.0).strong().color(theme::TEXT));
    ui.label(RichText::new(&artist).size(12.0).color(theme::TEXT_DIM));
    ui.label(RichText::new(&album).size(11.0).color(theme::TEXT_FAINT));
    add_to_playlist_buttons(app, ui, &f.path);
    ui.add_space(10.0);
    kv(ui, "size", &theme::fmt_bytes(f.size));
    let ext = f
        .path
        .extension()
        .map(|e| e.to_string_lossy().to_uppercase())
        .unwrap_or_default();
    if !ext.is_empty() {
        kv(ui, "format", &ext);
    }
    match &on_phone {
        Some(t) => kv(ui, "on iPhone", &format!("yes · {t}")),
        None => kv(ui, "on iPhone", "not on iPhone"),
    }
    ui.add_space(4.0);
    let path = f.path.display().to_string();
    ui.label(
        RichText::new(theme::clip(&path, 46))
            .monospace()
            .size(10.0)
            .color(theme::TEXT_FAINT),
    )
    .on_hover_text(&path);

}

// ---------------------------------------------------------------------------
// Photos
// ---------------------------------------------------------------------------

fn photos_inspector(app: &mut FilesApp, ui: &mut Ui) -> Option<Cmd> {
    let mut pending = None;

    let selected = app.selected_photo.clone().and_then(|path| {
        app.photos
            .iter()
            .find(|e| e.full_path == path)
            .cloned()
            .or_else(|| {
                Some(crate::afc::FsEntry {
                    full_path: path.clone(),
                    is_dir: false,
                    name: path.rsplit('/').next().unwrap_or("file").to_string(),
                    file_size: None,
                    mtime_ns: None,
                })
            })
    });

    match selected {
        Some(e) => {
            theme::section_label(ui, "Selected photo");
            ui.add_space(6.0);
            let w = ui.available_width().min(240.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 160.0), Sense::hover());
            if ui.is_rect_visible(rect) {
                theme::paint_art(ui.painter(), rect, &e.full_path, Rounding::same(10.0));
            }
            ui.add_space(10.0);
            ui.label(RichText::new(&e.name).size(14.0).strong().color(theme::TEXT))
                .on_hover_text(&e.full_path);
            if let Some(size) = e.file_size {
                kv(ui, "size", &theme::fmt_bytes(size));
            }
            kv(ui, "folder", &parent_of(&e.full_path));
            ui.add_space(10.0);
            if ui
                .add_sized(
                    [ui.available_width(), 28.0],
                    egui::Button::new("Pull to computer"),
                )
                .clicked()
            {
                pending = Some(Cmd::Pull {
                    remote: e.full_path.clone(),
                    local: app.photo_export_dir.clone(),
                });
            }
            ui.add_space(18.0);
        }
        None => {
            theme::section_label(ui, "Photos");
            theme::meta(ui, "Select a tile to inspect or pull it off the device.");
            ui.add_space(18.0);
        }
    }

    theme::section_label(ui, "Import folder");
    let mut s = app.photo_export_dir.to_string_lossy().to_string();
    if path_field(ui, &mut s)
        .changed()
    {
        app.photo_export_dir = PathBuf::from(s);
        app.settings.photo_export_dir = app.photo_export_dir.clone();
        let _ = app.settings.save();
    }
    ui.add_space(6.0);
    theme::meta(ui, "Folder is created on first pull.");

    pending
}

fn parent_of(path: &str) -> String {
    path.trim_end_matches('/')
        .rsplit_once('/')
        .map(|(p, _)| {
            if p.is_empty() {
                "/".to_string()
            } else {
                p.to_string()
            }
        })
        .unwrap_or_else(|| "/".to_string())
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

fn files_inspector(app: &mut FilesApp, ui: &mut Ui) -> Option<Cmd> {
    theme::section_label(ui, "Location");
    ui.label(
        RichText::new(&app.current_path)
            .monospace()
            .size(12.0)
            .color(theme::TEXT_BODY),
    );
    ui.add_space(4.0);
    kv(ui, "entries", &app.entries.len().to_string());
    let dirs = app.entries.iter().filter(|e| e.is_dir).count();
    kv(ui, "folders", &dirs.to_string());
    let bytes: u64 = app.entries.iter().filter_map(|e| e.file_size).sum();
    kv(ui, "size", &theme::fmt_bytes(bytes));

    ui.add_space(18.0);
    theme::section_label(ui, "Pull target");
    let mut s = app.pull_local_path.to_string_lossy().to_string();
    if path_field(ui, &mut s)
        .changed()
    {
        app.pull_local_path = PathBuf::from(s);
    }
    ui.add_space(6.0);
    if icons::icon_button(ui, Icon::Download, "Pull current path").clicked() {
        return Some(Cmd::Pull {
            remote: app.current_path.clone(),
            local: app.pull_local_path.clone(),
        });
    }
    None
}

// ---------------------------------------------------------------------------
// Shared bits
// ---------------------------------------------------------------------------

fn contacts_inspector(ui: &mut Ui) {
    contacts_note(
        ui,
        "Contacts",
        "Contacts sync lives in the centre pane: desktop book, workspace and iPhone.",
    );
}

fn contacts_note(ui: &mut Ui, title: &str, body: &str) {
    theme::section_label(ui, title);
    theme::meta(ui, body);
}

fn kv(ui: &mut Ui, key: &str, value: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter();
    painter.text(
        Pos2::new(rect.left(), rect.center().y),
        Align2::LEFT_CENTER,
        key,
        FontId::proportional(12.0),
        theme::TEXT_DIM,
    );
    painter.text(
        Pos2::new(rect.right(), rect.center().y),
        Align2::RIGHT_CENTER,
        theme::clip(value, 24),
        FontId::proportional(12.0),
        theme::TEXT_BODY,
    );
}

