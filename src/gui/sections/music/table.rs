//! Track table: sortable header, dense rows, per-row presence dot.
//! Presence = best-effort local-folder match (see `scan`): green dot when the
//! track is also in the local music folder, blue when it is iPhone-only.

use eframe::egui::{
    self, Align, Align2, Color32, FontId, Layout, Pos2, RichText, Rounding, Sense, Shape,
    Stroke, Ui, Vec2,
};

use std::path::{Path, PathBuf};

use crate::catalog::{CatalogJson, TrackJson};
use crate::gui::theme;
use crate::gui::worker::Cmd;
use crate::gui::{FilesApp, MusicFilter, SortCol};

use super::super::music_helpers::{cell, display_name, fmt_ms, rating_stars, sort_key};

#[derive(Clone, Copy)]
pub struct Widths {
    pub check: f32,
    pub playlist: f32,
    pub dot: f32,
    pub title: f32,
    pub artist: f32,
    pub album: f32,
    pub time: f32,
    pub plays: f32,
    pub rating: f32,
}

impl Widths {
    pub fn for_ui(ui: &Ui) -> Self {
        let avail = ui.available_width();
        const CHECK: f32 = 26.0;
        const PLAYLIST: f32 = 118.0;
        const DOT: f32 = 16.0;
        const TIME: f32 = 52.0;
        const PLAYS: f32 = 46.0;
        const RATING: f32 = 78.0;
        let rest = (avail - CHECK - PLAYLIST - DOT - TIME - PLAYS - RATING - 16.0).max(220.0);
        Widths {
            check: CHECK,
            playlist: PLAYLIST,
            dot: DOT,
            title: rest * 0.40,
            artist: rest * 0.28,
            album: rest * 0.32,
            time: TIME,
            plays: PLAYS,
            rating: RATING,
        }
    }
}

/// Presence legend shown next to the search field.
pub fn presence_legend(ui: &mut Ui) {
    dot(ui, true);
    ui.label(RichText::new("on both").size(11.0).color(theme::TEXT_FAINT));
    ui.add_space(2.0);
    dot(ui, false);
    ui.label(
        RichText::new("iPhone only").size(11.0).color(theme::TEXT_FAINT),
    );
}

fn dot(ui: &mut Ui, both: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(12.0, 16.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        let color = if both { theme::OK } else { theme::BLUE };
        ui.painter().circle_filled(rect.center(), 3.5, color);
    }
    resp
}

pub fn filtered_tracks(
    cat: &CatalogJson,
    filter: MusicFilter,
    needle: &str,
    scan: Option<&crate::gui::sections::music::scan::LocalScan>,
) -> Vec<usize> {
    cat.tracks
        .iter()
        .enumerate()
        .filter(|(i, t)| match filter {
            MusicFilter::All => true,
            MusicFilter::RecentlyPlayed => {
                t.playback.play_count_recent > 0 || t.playback.has_been_played
            }
            MusicFilter::TopRated => t.playback.user_rating >= 80,
            MusicFilter::OnDevice => t.available_locally && t.afc_path.is_some(),
            MusicFilter::OnBoth => scan
                .map(|s| s.matched_local.get(*i).map(|m| m.is_some()).unwrap_or(false))
                .unwrap_or(false),
            MusicFilter::PhoneOnly => scan
                .map(|s| s.matched_local.get(*i).map(|m| m.is_none()).unwrap_or(false))
                .unwrap_or(false),
        })
        .filter(|(_, t)| {
            needle.is_empty()
                || t.title.to_lowercase().contains(needle)
                || t.artist.to_lowercase().contains(needle)
                || t.album.to_lowercase().contains(needle)
        })
        .map(|(i, _)| i)
        .collect()
}

pub fn sort_rows(cat: &CatalogJson, rows: &mut [usize], col: Option<SortCol>, asc: bool) {
    if col.is_none() {
        return;
    }
    rows.sort_by(|&a, &b| {
        let (ta, tb) = (&cat.tracks[a], &cat.tracks[b]);
        let ord = match col {
            Some(SortCol::Title) => sort_key(&ta.title).cmp(&sort_key(&tb.title)),
            Some(SortCol::Artist) => sort_key(&ta.artist)
                .cmp(&sort_key(&tb.artist))
                .then_with(|| ta.album.cmp(&tb.album))
                .then_with(|| ta.track_number.cmp(&tb.track_number)),
            Some(SortCol::Album) => sort_key(&ta.album)
                .cmp(&sort_key(&tb.album))
                .then_with(|| ta.disc_number.cmp(&tb.disc_number))
                .then_with(|| ta.track_number.cmp(&tb.track_number)),
            Some(SortCol::Time) => ta.total_time_ms.cmp(&tb.total_time_ms),
            Some(SortCol::Plays) => ta
                .playback
                .play_count_user
                .cmp(&tb.playback.play_count_user),
            Some(SortCol::Rating) => ta.playback.user_rating.cmp(&tb.playback.user_rating),
            None => std::cmp::Ordering::Equal,
        };
        if asc {
            ord
        } else {
            ord.reverse()
        }
    });
}

pub fn sort_header(app: &mut FilesApp, ui: &mut Ui, w: Widths) {
    let mut col = app.sort_col;
    let mut asc = app.sort_asc;
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(8.0);
        // Spacers for the per-row checkbox and presence-dot columns.
        let _ = ui.allocate_exact_size(Vec2::new(w.check, 22.0), Sense::hover());
        let _ = ui.allocate_exact_size(Vec2::new(w.dot, 22.0), Sense::hover());
        let mut head = |ui: &mut Ui, label: &str, width: f32, key: SortCol, right: bool| {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 22.0), Sense::click());
            let color = if col == Some(key) {
                theme::TEXT_BODY
            } else {
                theme::TEXT_FAINT
            };
            let font = FontId::proportional(10.0);
            let text = label.to_uppercase();
            let text_w = ui.fonts(|f| {
                f.layout_no_wrap(text.clone(), font.clone(), Color32::WHITE)
                    .size()
                    .x
            });
            let pad = 10.0;
            let (pos, align) = if right {
                (Pos2::new(rect.right() - pad, rect.center().y), Align2::RIGHT_CENTER)
            } else {
                (Pos2::new(rect.left() + pad, rect.center().y), Align2::LEFT_CENTER)
            };
            ui.painter().text(pos, align, &text, font, color);

            if col == Some(key) {
                let x0 = if right { pos.x - text_w - 9.0 } else { pos.x + text_w + 5.0 };
                let cy = pos.y;
                let pts = if asc {
                    vec![
                        Pos2::new(x0, cy + 3.0),
                        Pos2::new(x0 + 7.0, cy + 3.0),
                        Pos2::new(x0 + 3.5, cy - 2.0),
                    ]
                } else {
                    vec![
                        Pos2::new(x0, cy - 2.0),
                        Pos2::new(x0 + 7.0, cy - 2.0),
                        Pos2::new(x0 + 3.5, cy + 3.0),
                    ]
                };
                ui.painter().add(Shape::convex_polygon(pts, color, Stroke::NONE));
            }

            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                changed = true;
                if col == Some(key) {
                    asc = !asc;
                } else {
                    col = Some(key);
                    asc = true;
                }
            }
        };
        head(ui, "Title", w.title, SortCol::Title, false);
        head(ui, "Artist", w.artist, SortCol::Artist, false);
        head(ui, "Album", w.album, SortCol::Album, false);
        // Playlist column (not sortable): plain label.
        {
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(w.playlist, 22.0), Sense::hover());
            if ui.is_rect_visible(rect) {
                ui.painter().text(
                    Pos2::new(rect.left() + 10.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    "PLAYLIST",
                    FontId::proportional(10.0),
                    theme::TEXT_FAINT,
                );
            }
        }
        head(ui, "Time", w.time, SortCol::Time, true);
        head(ui, "Plays", w.plays, SortCol::Plays, true);
        head(ui, "Rating", w.rating, SortCol::Rating, false);
    });

    if changed {
        app.sort_col = col;
        app.sort_asc = asc;
    }
    ui.add_space(4.0);
}

/// Per-row playlist dropdown (iPhoneMagic-style): label is the first
/// playlist containing this track (or "+ Playlist"); the menu lists
/// every user playlist with membership checkboxes.
pub(crate) fn playlist_cell(ui: &mut Ui, app: &mut FilesApp, width: f32, path: Option<&Path>) {
    let label = match path {
        Some(p) => {
            let mut first: Option<&str> = None;
            let mut count = 0usize;
            for pl in &app.settings.playlists {
                if pl.paths.iter().any(|x| x == p) {
                    if first.is_none() {
                        first = Some(&pl.name);
                    }
                    count += 1;
                }
            }
            match first {
                Some(name) if count > 1 => format!("{name} +{}", count - 1),
                Some(name) => name.to_string(),
                None => "+ Playlist".to_string(),
            }
        }
        None => "+ Playlist".to_string(),
    };
    ui.allocate_ui_with_layout(
        Vec2::new(width, 20.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.menu_button(theme::clip(&label, 16), |ui| {
                match path {
                    None => {
                        ui.add_enabled(
                            false,
                            egui::Button::new("Not in local music folder"),
                        );
                    }
                    Some(p) => {
                        if app.settings.playlists.is_empty() {
                            ui.label("No playlists yet — create one in the sidebar.");
                        }
                        for i in 0..app.settings.playlists.len() {
                            let name = app.settings.playlists[i].name.clone();
                            let mut member =
                                app.settings.playlists[i].paths.iter().any(|x| x == p);
                            if ui.checkbox(&mut member, &name).changed() {
                                if member {
                                    app.add_files_to_playlist(i, &[p.to_path_buf()]);
                                } else {
                                    app.remove_files_from_playlist(i, &[p.to_path_buf()]);
                                }
                            }
                        }
                    }
                }
            });
        },
    );
}

pub fn track_row(
    app: &mut FilesApp,
    ui: &mut Ui,
    idx: usize,
    t: &TrackJson,
    w: &Widths,
) -> Option<Cmd> {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 26.0),
        Sense::click_and_drag(),
    );
    let selected = app.selected_track == Some(t.sync_id);
    let in_multi = app.selected_tracks.contains(&t.sync_id);
    if ui.is_rect_visible(rect) {
        if selected {
            ui.painter().rect_filled(
                rect,
                Rounding::same(5.0),
                theme::ACCENT.gamma_multiply(0.22),
            );
        } else if in_multi {
            ui.painter().rect_filled(
                rect,
                Rounding::same(5.0),
                theme::ACCENT.gamma_multiply(0.10),
            );
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(rect, Rounding::same(5.0), theme::ROW_HOVER);
        }
    }
    if resp.drag_started() {
        let ids: Vec<u64> =
            if in_multi && app.selected_tracks.len() > 1 {
                app.selected_tracks.iter().cloned().collect()
            } else {
                app.selected_tracks.clear();
                app.selected_tracks.insert(t.sync_id);
                vec![t.sync_id]
            };
        let payload: Vec<PathBuf> = ids
            .iter()
            .filter_map(|id| {
                app.catalog
                    .as_ref()
                    .and_then(|c| c.tracks.iter().position(|x| x.sync_id == *id))
                    .and_then(|i| app.local_path_for_track(i).map(|pp| pp.to_path_buf()))
            })
            .collect();
        app.drag_payload = Some(payload);
    }
    if resp.drag_released() {
        app.drag_payload = None;
    }
    // Manual drag fallback: egui widget-drag can lose to row cells /
    // ScrollArea, so track pointer press origin ourselves.
    {
        let key = t.sync_id.to_string();
        let pressed = ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary));
        if pressed && resp.hovered() {
            let ids: Vec<u64> = if in_multi && app.selected_tracks.len() > 1 {
                app.selected_tracks.iter().cloned().collect()
            } else {
                vec![t.sync_id]
            };
            let payload: Vec<PathBuf> = ids
                .iter()
                .filter_map(|id| {
                    app.catalog
                        .as_ref()
                        .and_then(|c| c.tracks.iter().position(|x| x.sync_id == *id))
                        .and_then(|i| app.local_path_for_track(i).map(|pp| pp.to_path_buf()))
                })
                .collect();
            app.drag_pending = Some((key, payload));
            app.drag_origin = ui.input(|i| i.pointer.interact_pos());
        }
        if app.drag_payload.is_none() {
            if let Some((k, payload)) = app.drag_pending.clone() {
                if k == t.sync_id.to_string() {
                    let down = ui.input(|i| i.pointer.primary_down());
                    let far = match (app.drag_origin, ui.input(|i| i.pointer.interact_pos())) {
                        (Some(o), Some(pos)) => o.distance(pos) > 8.0,
                        _ => false,
                    };
                    if down && far {
                        app.drag_payload = Some(payload);
                    }
                }
            }
        }
        if ui.input(|i| i.pointer.any_released()) {
            app.drag_payload = None;
            app.drag_pending = None;
            app.drag_origin = None;
        }
    }
    if resp.double_clicked() {
        match app.local_path_for_track(idx).map(|pp| pp.to_path_buf()) {
            Some(path) => match app.player.as_mut() {
                Some(player) => {
                    if !player.load_files(vec![path], 0) {
                        app.status = "couldn't play that file (unsupported format?)".into();
                    }
                }
                None => app.status = "no audio output available".into(),
            },
            None => match t.afc_path.as_deref() {
                Some(remote) => app.preview_phone_track(t.sync_id, remote),
                None => app.status = "no playable file for this track".into(),
            },
        }
    }
    let row_clicked = resp.clicked();
    let ctrl_click = ui.input(|i| i.modifiers.command);

    let mut child = ui.child_ui(rect, Layout::left_to_right(Align::Center));
    child.spacing_mut().item_spacing.x = 0.0;
    child.add_space(8.0);

    // Select checkbox: toggles this track in the multi-selection
    // without disturbing the rest (plain row click = single select).
    let mut checked = in_multi;
    let cb_clicked = child
        .allocate_ui_with_layout(
            Vec2::new(w.check, 20.0),
            Layout::left_to_right(Align::Center),
            |ui| ui.checkbox(&mut checked, ""),
        )
        .inner
        .clicked();
    if cb_clicked {
        if !app.selected_tracks.remove(&t.sync_id) {
            app.selected_tracks.insert(t.sync_id);
        }
    } else if row_clicked {
        app.selected_track = Some(t.sync_id);
        if ctrl_click {
            if !app.selected_tracks.remove(&t.sync_id) {
                app.selected_tracks.insert(t.sync_id);
            }
        } else {
            app.selected_tracks.clear();
            app.selected_tracks.insert(t.sync_id);
        }
    }

    // Presence dot: green when also in the local folder, blue when the scan
    // found no match, hollow/faint when no folder scan has run yet.
    let (dot_color, dot_filled) = if app.local_scan.is_none() {
        (theme::TEXT_FAINT, false)
    } else if app.local_path_for_track(idx).is_some() {
        (theme::OK, true)
    } else {
        (theme::BLUE, true)
    };
    let dot_rect = {
        let (r, _) = child.allocate_exact_size(Vec2::new(w.dot, 20.0), Sense::hover());
        r
    };
    if child.is_rect_visible(dot_rect) {
        if dot_filled {
            child.painter().circle_filled(dot_rect.center(), 3.5, dot_color);
        } else {
            child
                .painter()
                .circle_stroke(dot_rect.center(), 3.5, Stroke::new(1.0, dot_color));
        }
    }

    let title_color = if selected {
        theme::TEXT
    } else {
        theme::TEXT_BODY
    };
    let stars = rating_stars(t.playback.user_rating);
    let dim = theme::TEXT_DIM;

    cell(
        &mut child,
        w.title,
        &theme::clip(&t.title, 44),
        FontId::proportional(13.0),
        title_color,
        false,
    );
    cell(
        &mut child,
        w.artist,
        &theme::clip(display_name(&t.artist), 26),
        FontId::proportional(12.0),
        dim,
        false,
    );
    cell(
        &mut child,
        w.album,
        &theme::clip(display_name(&t.album), 30),
        FontId::proportional(12.0),
        dim,
        false,
    );
    let row_local_path = app.local_path_for_track(idx).map(|p| p.to_path_buf());
    playlist_cell(&mut child, app, w.playlist, row_local_path.as_deref());
    cell(
        &mut child,
        w.time,
        &fmt_ms(t.total_time_ms),
        FontId::monospace(11.0),
        theme::TEXT_FAINT,
        true,
    );
    let plays = if t.playback.play_count_user > 0 {
        t.playback.play_count_user.to_string()
    } else {
        String::new()
    };
    cell(
        &mut child,
        w.plays,
        &plays,
        FontId::proportional(11.0),
        theme::TEXT_FAINT,
        true,
    );
    cell(
        &mut child,
        w.rating,
        &stars,
        FontId::proportional(11.0),
        theme::STAR,
        false,
    );

    None
}
