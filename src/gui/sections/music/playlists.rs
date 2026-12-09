//! # Playlists centre view
//!
//! Two kinds of playlist, both reachable from the rail Playlists rows:
//! - **Smart playlists** — the existing groupings (Recently played, Top
//!   rated, On device on the phone; On both, iPhone only, Computer only
//!   locally). Clicking one applies its filter/view.
//! - **My playlists** — user-created lists of local files (persisted in
//!   Settings), built from the Local Library selection. Pushed to the
//!   phone by locked MediaLibrary surgery (`musicplaylists`, Phase 6).
//! - **Playlists · iPhone** — user playlists read from the phone's
//!   library containers on every catalogue load (member tracks by
//!   sync_id; their files export with a two-way sync).

use eframe::egui::{
    self, Align, FontId, Layout, RichText, Rounding, ScrollArea, Sense, TextEdit, Ui, Vec2,
};

use crate::gui::theme;
use crate::gui::worker::Cmd;
use crate::gui::{FilesApp, MusicFilter, MusicView};

use super::local::{file_album, file_title};

pub fn playlists_ui(app: &mut FilesApp, ui: &mut Ui) -> Option<Cmd> {
    if let Some(idx) = app.selected_playlist {
        if idx < app.settings.playlists.len() {
            detail(app, ui, idx);
            return None;
        }
        app.selected_playlist = None;
    }
    if let Some(idx) = app.selected_phone_playlist {
        let valid = app
            .catalog
            .as_ref()
            .map(|c| idx < c.playlists.len())
            .unwrap_or(false);
        if valid {
            phone_detail(app, ui, idx);
            return None;
        }
        app.selected_phone_playlist = None;
    }

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            theme::h1(ui, "Playlists");
            theme::meta(
                ui,
                "Smart playlists follow the library filters. Your own playlists hold local files; phone playlists are pulled from the device library on load.",
            );
        });
    });
    ui.add_space(14.0);

    let mut pending: Option<Cmd> = None;

    // Create playlist
    ui.horizontal(|ui| {
        ui.add_sized(
            [260.0, 32.0],
            TextEdit::singleline(&mut app.new_playlist_name)
                .hint_text("New playlist name")
                .margin(Vec2::new(10.0, 6.0)),
        );
        if ui
            .add_sized([150.0, 32.0], egui::Button::new("Create playlist"))
            .clicked()
        {
            let name = app.new_playlist_name.trim().to_string();
            if !name.is_empty() {
                app.settings.playlists.push(crate::gui::settings::UserPlaylist {
                    name,
                    paths: Vec::new(),
                });
                app.new_playlist_name = String::new();
                let _ = app.settings.save();
                app.selected_playlist = Some(app.settings.playlists.len() - 1);
            }
        }
    });

    // Smart · iPhone
    let (recent, top, on_device) = match app.catalog.as_ref() {
        Some(c) => (
            c.tracks
                .iter()
                .filter(|t| t.playback.play_count_recent > 0 || t.playback.has_been_played)
                .count(),
            c.tracks.iter().filter(|t| t.playback.user_rating >= 80).count(),
            c.tracks
                .iter()
                .filter(|t| t.available_locally && t.afc_path.is_some())
                .count(),
        ),
        None => (0, 0, 0),
    };
    ui.add_space(18.0);
    theme::section_label(ui, "Smart · iPhone");
    ui.add_space(6.0);
    let mut apply_phone: Option<MusicFilter> = None;
    for (name, desc, count, filter) in [
        ("Recently played", "Played on the phone this period", recent, MusicFilter::RecentlyPlayed),
        ("Top rated", "Rated 80% or higher on the phone", top, MusicFilter::TopRated),
        ("On device", "Downloaded and playable offline", on_device, MusicFilter::OnDevice),
    ] {
        if smart_row(ui, name, desc, &count.to_string(), app.music_filter == filter && app.music_view == MusicView::Library, None, "") {
            apply_phone = Some(filter);
        }
    }
    if let Some(f) = apply_phone {
        app.music_filter = f;
        app.music_view = MusicView::Library;
    }

    // Playlists · iPhone (pulled from the phone library on load;
    // their tracks' files export with a two-way sync)
    ui.add_space(18.0);
    ui.horizontal(|ui| {
        theme::section_label(ui, "Playlists · iPhone");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Refresh").clicked() {
                app.status = "refreshing phone library…".into();
                pending = Some(Cmd::Catalog);
            }
        });
    });
    ui.add_space(6.0);
    match app.catalog.as_ref() {
        None => theme::meta(ui, "Load the iPhone library to see its playlists."),
        Some(c) if c.playlists.is_empty() => {
            theme::meta(ui, "No playlists on the phone yet.")
        }
        Some(c) => {
            let mut open_phone: Option<usize> = None;
            for (i, pl) in c.playlists.iter().enumerate() {
                if smart_row(
                    ui,
                    &pl.name,
                    "On the phone",
                    &pl.sync_ids.len().to_string(),
                    false,
                    None,
                    &pl.name,
                ) {
                    open_phone = Some(i);
                }
            }
            if let Some(i) = open_phone {
                app.selected_phone_playlist = Some(i);
                app.selected_playlist = None;
            }
        }
    }

    // Smart · Local / computer
    let (matched, phone_only, computer_only) = match &app.local_scan {
        Some(s) => (s.matched_count(), s.phone_only.len(), s.local_only.len()),
        None => (0, 0, 0),
    };
    ui.add_space(18.0);
    theme::section_label(ui, "Smart · This computer");
    ui.add_space(6.0);
    let mut apply_local: Option<u8> = None; // 0 both, 1 phone-only, 2 computer-only
    if smart_row(ui, "On both", "In the local folder and on the iPhone", &matched.to_string(), app.music_filter == MusicFilter::OnBoth && app.music_view == MusicView::Library, None, "") {
        apply_local = Some(0);
    }
    if smart_row(ui, "iPhone only", "On the phone, not in the local folder", &phone_only.to_string(), app.music_filter == MusicFilter::PhoneOnly && app.music_view == MusicView::Library, None, "") {
        apply_local = Some(1);
    }
    if smart_row(ui, "Computer only", "Local files not yet on the iPhone", &computer_only.to_string(), app.music_view == MusicView::Local && app.local_computer_only, None, "") {
        apply_local = Some(2);
    }
    match apply_local {
        Some(0) => {
            app.music_filter = MusicFilter::OnBoth;
            app.music_view = MusicView::Library;
        }
        Some(1) => {
            app.music_filter = MusicFilter::PhoneOnly;
            app.music_view = MusicView::Library;
        }
        Some(2) => {
            app.music_view = MusicView::Local;
            app.local_sort = 0;
            app.local_computer_only = true;
        }
        _ => {}
    }

    // My playlists
    ui.add_space(18.0);
    theme::section_label(ui, "My playlists");
    ui.add_space(6.0);
    if app.settings.playlists.is_empty() {
        theme::meta(
            ui,
            "No playlists yet — create one above, then add files from the Local Library inspector.",
        );
        return pending;
    }
    let names: Vec<(String, usize)> = app
        .settings
        .playlists
        .iter()
        .map(|p| (p.name.clone(), p.paths.len()))
        .collect();
    // First-track cover per playlist (real embedded art when the
    // first file has scanned artwork, gradient otherwise).
    let mut thumbs: Vec<(Option<eframe::egui::TextureHandle>, String)> = Vec::new();
    if let Some(scan) = app.local_scan.as_ref() {
        let files = scan.files.clone();
        let dir = scan.dir.clone();
        let all_paths: Vec<Vec<std::path::PathBuf>> = app
            .settings
            .playlists
            .iter()
            .map(|p| p.paths.clone())
            .collect();
        for paths in &all_paths {
            let mut entry = (None, String::new());
            if let Some(f) = paths.iter().find_map(|pp| files.iter().find(|f| &f.path == pp)) {
                entry.1 = format!(
                    "{}|{}",
                    file_album(f, &dir),
                    crate::gui::sections::music::local::file_artist(f)
                );
                let ctx = ui.ctx().clone();
                entry.0 = crate::gui::sections::music::local::local_cover(app, &ctx, f, &dir);
            }
            thumbs.push(entry);
        }
    } else {
        thumbs = vec![(None, String::new()); names.len()];
    }
    let mut open: Option<usize> = None;
    ScrollArea::vertical()
        .id_source("my_playlists")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(760.0));
            for (i, (name, n)) in names.iter().enumerate() {
                let (thumb, seed) = &thumbs[i];
                if smart_row(
                    ui,
                    name,
                    "Your playlist",
                    &format!("({n})"),
                    false,
                    thumb.as_ref(),
                    seed,
                ) {
                    open = Some(i);
                }
            }
        });
    if let Some(i) = open {
        app.selected_playlist = Some(i);
    }
    pending
}

fn smart_row(
    ui: &mut Ui,
    name: &str,
    desc: &str,
    count: &str,
    active: bool,
    thumb: Option<&eframe::egui::TextureHandle>,
    seed: &str,
) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width().min(760.0), 44.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let bg = if active {
            theme::ACCENT.gamma_multiply(0.16)
        } else if resp.hovered() {
            theme::ROW_HOVER
        } else {
            theme::RAIL_BG
        };
        ui.painter()
            .rect_filled(rect, Rounding::same(10.0), bg);
        ui.painter().rect_stroke(
            rect,
            Rounding::same(10.0),
            egui::Stroke::new(1.0, theme::BORDER),
        );
        let mut child = ui.child_ui(rect.shrink(10.0), Layout::left_to_right(Align::Center));
        if thumb.is_some() || !seed.is_empty() {
            theme::art_tile_with(&mut child, 32.0, seed, thumb);
            child.add_space(4.0);
        }
        child.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(theme::clip(name, 40)).size(13.0).strong().color(theme::TEXT));
            ui.label(RichText::new(theme::clip(desc, 48)).size(11.0).color(theme::TEXT_FAINT));
        });
        child.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(count.to_string())
                    .monospace()
                    .size(12.0)
                    .color(theme::TEXT_FAINT),
            );
        });
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// Detail view for a playlist pulled from the phone library:
/// member tracks resolved by sync_id against the loaded catalogue.
fn phone_detail(app: &mut FilesApp, ui: &mut Ui, idx: usize) {
    let Some(catalog) = app.catalog.clone() else {
        return;
    };
    let playlist = &catalog.playlists[idx];

    ui.horizontal(|ui| {
        if ui.add_sized([120.0, 30.0], egui::Button::new("< Playlists")).clicked() {
            app.selected_phone_playlist = None;
        }
    });
    ui.add_space(10.0);
    theme::h1(ui, &playlist.name);
    theme::meta(
        ui,
        &format!(
            "{} tracks · on the phone · pulled from the phone library on load",
            playlist.sync_ids.len()
        ),
    );
    ui.add_space(12.0);
    theme::meta(
        ui,
        "Track files export to your music folder with a two-way sync.",
    );
    ui.add_space(12.0);

    ScrollArea::vertical()
        .id_source("phone_playlist_tracks")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(760.0));
            for sid in &playlist.sync_ids {
                let Some(t) = catalog.tracks.iter().find(|t| t.sync_id == *sid) else {
                    continue;
                };
                let secs = t.total_time_ms / 1000;
                smart_row(
                    ui,
                    &t.title,
                    &t.artist,
                    &format!("{}:{:02}", secs / 60, secs % 60),
                    false,
                    None,
                    &t.album,
                );
            }
        });
}

fn detail(app: &mut FilesApp, ui: &mut Ui, idx: usize) {
    let playlist = app.settings.playlists[idx].clone();

    ui.horizontal(|ui| {
        if ui.add_sized([120.0, 30.0], egui::Button::new("< Playlists")).clicked() {
            app.selected_playlist = None;
            return;
        }
        ui.add_space(6.0);
        if ui.add_sized([140.0, 30.0], egui::Button::new("Send to iPhone")).clicked() {
            let _ = app.push_user_playlists();
        }
        ui.add_space(6.0);
        if ui.add_sized([130.0, 30.0], egui::Button::new("Delete playlist")).clicked() {
            app.settings.playlists.remove(idx);
            let _ = app.settings.save();
            app.selected_playlist = None;
            return;
        }
    });
    ui.add_space(10.0);
    theme::h1(ui, &playlist.name);
    theme::meta(
        ui,
        &format!(
            "{} tracks · stored locally · Send to iPhone copies it to the phone",
            playlist.paths.len()
        ),
    );
    ui.add_space(12.0);

    ui.add_space(12.0);
    theme::meta(ui, "Click a song to select it · double-click to play.");
    ui.add_space(6.0);

    if playlist.paths.is_empty() {
        theme::meta(
            ui,
            "This playlist is empty — add songs via the Playlist dropdown in a song list, or drag them onto this playlist in the sidebar.",
        );
        return;
    }
    let scan_files: Vec<_> = app
        .local_scan
        .as_ref()
        .map(|s| s.files.clone())
        .unwrap_or_default();
    let scan_dir = app
        .local_scan
        .as_ref()
        .map(|s| s.dir.clone())
        .unwrap_or_default();

    // Dominant artist across resolvable tracks: rows by that artist
    // show their album instead of repeating the same artist name.
    let dominant_artist: Option<String> = {
        let mut counts: std::collections::HashMap<String, usize> = Default::default();
        for pp in &playlist.paths {
            if let Some(f) = scan_files.iter().find(|f| &f.path == pp) {
                *counts
                    .entry(crate::gui::sections::music::local::file_artist(f))
                    .or_insert(0) += 1;
            }
        }
        counts.into_iter().max_by_key(|(_, n)| *n).map(|(a, _)| a)
    };

    let mut remove_at: Option<usize> = None;
    ScrollArea::vertical()
        .id_source("playlist_tracks")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(760.0));
            for (i, path) in playlist.paths.iter().enumerate() {
                let resolved = scan_files.iter().find(|f| &f.path == path);
                let (rect, resp) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width().min(760.0), 40.0),
                    Sense::click(),
                );
                let is_current = app
                    .player
                    .as_ref()
                    .map(|pl| pl.current.as_deref() == Some(path.as_path()))
                    .unwrap_or(false);
                if ui.is_rect_visible(rect) {
                    if is_current {
                        ui.painter().rect_filled(
                            rect,
                            Rounding::same(6.0),
                            theme::ACCENT.gamma_multiply(0.18),
                        );
                    } else if resp.hovered() {
                        ui.painter()
                            .rect_filled(rect, Rounding::same(6.0), theme::ROW_HOVER);
                    }
                }
                if resp.clicked() {
                    app.selected_local = Some(path.clone());
                }
                if resp.double_clicked() && resolved.is_some() {
                    let queue: Vec<std::path::PathBuf> = playlist
                        .paths
                        .iter()
                        .filter(|pp| scan_files.iter().any(|sf| &sf.path == *pp))
                        .cloned()
                        .collect();
                    if let Some(pos) = queue.iter().position(|q| q == path) {
                        match app.player.as_mut() {
                            Some(player) => {
                                if !player.load_files(queue, pos) {
                                    app.status =
                                        "couldn't play that file (unsupported format?)".into();
                                }
                            }
                            None => {
                                app.status = "no audio output available".into();
                            }
                        }
                    }
                }
                let mut child = ui.child_ui(rect, Layout::left_to_right(Align::Center));
                match resolved {
                    Some(f) => {
                        let cover = {
                            let ctx = child.ctx().clone();
                            crate::gui::sections::music::local::local_cover(app, &ctx, f, &scan_dir)
                        };
                        theme::art_tile_with(&mut child, 30.0, &format!("{}|{}", file_album(f, &scan_dir), crate::gui::sections::music::local::file_artist(f)), cover.as_ref());
                        child.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(
                                RichText::new(theme::clip(&file_title(f), 44))
                                    .size(12.5)
                                    .color(theme::TEXT_BODY),
                            );
                            let artist = crate::gui::sections::music::local::file_artist(f);
                            let second_line =
                                if dominant_artist.as_deref() == Some(artist.as_str()) {
                                    file_album(f, &scan_dir)
                                } else {
                                    artist
                                };
                            ui.label(
                                RichText::new(theme::clip(&second_line, 44))
                                    .size(11.0)
                                    .color(theme::TEXT_FAINT),
                            );
                        });
                        child.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Remove").clicked() {
                                remove_at = Some(i);
                            }
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(theme::fmt_bytes(f.size))
                                    .monospace()
                                    .size(11.0)
                                    .color(theme::TEXT_FAINT),
                            );
                        });
                    }
                    None => {
                        child.label(
                            RichText::new(theme::clip(&path.display().to_string(), 56))
                                .monospace()
                                .size(11.0)
                                .color(theme::TEXT_FAINT),
                        );
                        child.label(RichText::new("missing").size(11.0).color(theme::STAR));
                        child.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Remove").clicked() {
                                remove_at = Some(i);
                            }
                        });
                    }
                }
                ui.add_space(4.0);
            }
        });
    if let Some(i) = remove_at {
        if let Some(p) = app.settings.playlists.get_mut(idx) {
            if i < p.paths.len() {
                p.paths.remove(i);
            }
        }
        let _ = app.settings.save();
    }
    let _ = FontId::proportional(12.0);
}
