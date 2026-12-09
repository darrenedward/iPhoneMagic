//! # Photos section
//!
//! Browses `/DCIM` one folder at a time (flat listing — recursive scans of a
//! camera roll take far too long), auto-opening 100APPLE on first load.
//! Tiles show iOS's cached previews; clicking one expands it in a
//! viewer that prefers the full-resolution original.

use eframe::egui::{
    self, Align, Align2, Color32, FontId, Layout, Pos2, Rect, RichText, Rounding, ScrollArea,
    Sense, Shape, Stroke, Ui, Vec2,
};

use crate::afc::FsEntry;

use super::super::icons::{self, Icon};
use super::super::worker::Cmd;
use super::super::{theme, FilesApp};
use super::photos_overlays::{live_badge, stem_lower};

pub(crate) const TILE: f32 = 128.0;

pub fn photos_ui(app: &mut FilesApp, ui: &mut Ui) -> Option<Cmd> {
    let mut pending = None;
    if app.photo_wizard_step > 0 {
        super::photos_wizard::wizard_ui(app, ui);
        return pending;
    }
    if app.photo_local {
        return super::photos_local::local_ui(app, ui);
    }
    let shown_path = if app.photo_path == crate::gui::PHOTOS_ALL {
        "Phone Library".to_string()
    } else {
        app.photo_path.clone()
    };

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            theme::h1(ui, "Photos");
            let subtitle = if app.photos.is_empty() {
                "DCIM not loaded".to_string()
            } else {
                let bytes: u64 = app
                    .photos
                    .iter()
                    .filter_map(|e| if e.is_dir { None } else { e.file_size })
                    .sum();
                format!(
                    "{} items · {} · {}",
                    app.photos.len(),
                    theme::fmt_bytes(bytes),
                    shown_path
                )
            };
            theme::meta(ui, &subtitle);
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !app.photo_sel.is_empty() {
                let n = app.photo_sel.len();
                if ui.button(format!("Remove {n} from phone…")).clicked() {
                    app.confirm_remove_photos =
                        Some(app.photo_sel.iter().cloned().collect());
                }
            }
            if ui.button("Push photos…").clicked() {
                let picked = rfd::FileDialog::new()
                    .set_title("Choose photos to push to the phone library")
                    .add_filter("Photos", &["jpg", "jpeg", "png"])
                    .pick_files();
                if let Some(files) = picked {
                    if !files.is_empty() {
                        let state =
                            crate::gui::settings::effective_state_dir(&app.settings);
                        app.photo_op_start("Pushing photos to phone…");
                        app.send_cmd(Cmd::PhotoPush { state, files });
                        app.status = "pushing photos…".into();
                    }
                }
            }
            if icons::icon_button(ui, Icon::Refresh, "Rescan").clicked() {
                app.photo_thumbs_requested.clear();
                app.local_photos_dir = std::path::PathBuf::new();
                let state = crate::gui::settings::effective_state_dir(&app.settings);
                app.photo_op_start("Loading phone albums…");
                app.send_cmd(Cmd::PhotoAlbumsList { state, force: true });
                pending = Some(Cmd::ListPhotos {
                    path: app.photo_path.clone(),
                });
            }
        });
    });
    super::photos_overlays::photo_progress_panel(app, ui);
    if app.connected {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            for (label, kind) in [("All", 0u8), ("Photos", 1), ("Videos", 2)] {
                let selected = app.photo_kind == kind;
                let btn = egui::Button::new(RichText::new(label).size(12.0))
                    .fill(if selected {
                        theme::PILL_HOVER
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(if selected {
                        Stroke::new(1.0, theme::PILL_BORDER_HOVER)
                    } else {
                        Stroke::new(1.0, Color32::TRANSPARENT)
                    });
                if ui.add(btn).clicked() {
                    app.photo_kind = kind;
                }
            }
        });
    }
    if let Some(album_id) = app.photo_album_filter {
        let album = app
            .photo_albums
            .iter()
            .find(|a| a.id == album_id)
            .cloned();
        match album {
            Some(album) => {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    theme::meta(
                        ui,
                        &format!("Album: {} · {} photos", album.title, album.count),
                    );
                    if ui.button("×").clicked() {
                        app.photo_album_filter = None;
                    }
                    if ui.button("Delete album").clicked() {
                        let state =
                            crate::gui::settings::effective_state_dir(&app.settings);
                        app.photo_op_start("Deleting album…");
                        app.send_cmd(Cmd::PhotoAlbumMutate {
                            state,
                            mutation: crate::photosync::AlbumMutation::Delete(album_id),
                        });
                        app.photo_album_filter = None;
                        app.status = "deleting album…".into();
                    }
                });
            }
            None => {
                app.photo_album_filter = None;
            }
        }
    }
    ui.add_space(18.0);

    if !app.connected {
        ui.vertical_centered(|ui| {
            ui.add_space(60.0);
            ui.label(
                RichText::new("Connect a device to browse photos")
                    .size(14.0)
                    .color(theme::TEXT_DIM),
            );
        });
        return pending;
    }

    if app.photos.is_empty() {
        ui.vertical_centered(|ui| {
            ui.add_space(50.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
            icons::paint(ui.painter(), rect, Icon::Photos, theme::TEXT_FAINT);
            ui.add_space(12.0);
            ui.label(
                RichText::new("Nothing listed yet")
                    .size(15.0)
                    .strong()
                    .color(theme::TEXT_BODY),
            );
            ui.add_space(4.0);
            theme::meta(ui, "Scan DCIM to list the camera roll.");
            ui.add_space(14.0);
            if ui
                .add_sized([160.0, 30.0], egui::Button::new("Scan DCIM"))
                .clicked()
            {
                pending = Some(Cmd::ListPhotos {
                    path: app.photo_path.clone(),
                });
            }
        });
        return pending;
    }

    if app.photo_viewer.is_some() {
        super::photos_overlays::viewer_ui(app, ui);
        return pending;
    }

    let entries = app.photos.clone();
    let member_set: Option<std::collections::HashSet<String>> = app
        .photo_album_filter
        .and_then(|id| app.photo_albums.iter().find(|a| a.id == id))
        .map(|a| a.members.iter().cloned().collect());
    // Live-photo pairs: a still whose .MOV sibling shares its stem.
    let live_stems: std::collections::HashSet<String> = entries
        .iter()
        .filter(|e| !e.is_dir && is_video(&e.name))
        .map(|e| stem_lower(&e.name))
        .collect();
    ScrollArea::vertical()
        .id_source("photo_grid")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Manual row chunking: horizontal_wrapped misaligns the
            // first tile of each row (egui flow quirk).
            let mut visible: Vec<&FsEntry> = Vec::new();
            for entry in entries.iter() {
                if let Some(set) = &member_set {
                    if !entry.is_dir && !set.contains(&entry.full_path) {
                        continue;
                    }
                }
                if !entry.is_dir && app.photo_path != "/DCIM" {
                    match app.photo_kind {
                        1 if is_video(&entry.name) => continue,
                        2 if !is_video(&entry.name) => continue,
                        _ => {}
                    }
                }
                visible.push(entry);
            }
            let cols = (((ui.available_width() + 6.0) / (TILE + 6.0)).floor() as usize).max(1);
            for row in visible.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 12.0);
                    for entry in row {
                        if let Some(cmd) = tile(app, ui, entry, &live_stems) {
                            pending = Some(cmd);
                        }
                    }
                });
                ui.add_space(12.0);
            }
        });

    pending
}

fn tile(
    app: &mut FilesApp,
    ui: &mut Ui,
    e: &FsEntry,
    live_stems: &std::collections::HashSet<String>,
) -> Option<Cmd> {
    let mut cmd = None;
    // Exact outer rect + child_ui (not allocate_ui_with_layout):
    // the latter misaligned the first tile of each row.
    let (outer, _) =
        ui.allocate_exact_size(Vec2::new(TILE, TILE + 36.0), Sense::hover());
    let mut ui = ui.child_ui(outer, Layout::top_down(Align::LEFT));
    ui.set_max_width(TILE);
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(TILE), Sense::click());
            let selected = app.selected_photo.as_deref() == Some(e.full_path.as_str());
            if ui.is_rect_visible(rect) {
                if e.is_dir {
                    folder_tile(&ui, rect, &e.name);
                } else {
                    if let Some(tex) = app.photo_thumbs.get(&e.full_path) {
                        photo_thumb(&ui, rect, tex);
                    } else {
                        theme::paint_art(ui.painter(), rect, &e.full_path, Rounding::same(6.0));
                        if !app.photo_thumbs_requested.contains(&e.full_path) {
                            app.photo_thumbs_requested.insert(e.full_path.clone());
                            app.send_cmd(Cmd::PhotoThumb {
                                photo_path: e.full_path.clone(),
                            });
                        }
                    }
                    if is_video(&e.name) {
                        play_badge(&ui, rect);
                    } else if live_stems.contains(&stem_lower(&e.name)) {
                        live_badge(&ui, rect);
                    }
                }
                if selected || app.photo_sel.contains(&e.full_path) {
                    ui.painter().rect_stroke(
                        rect.expand(2.0),
                        Rounding::same(8.0),
                        Stroke::new(if selected { 2.0 } else { 1.5 }, theme::ACCENT_HI),
                    );
                }
            }
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.double_clicked() {
                if !e.is_dir {
                    app.selected_photo = Some(e.full_path.clone());
                    app.photo_viewer = Some(e.full_path.clone());
                    if !is_video(&e.name)
                        && !app.photo_full_requested.contains(&e.full_path)
                    {
                        app.photo_full_requested.insert(e.full_path.clone());
                        app.send_cmd(Cmd::PhotoFull {
                            photo_path: e.full_path.clone(),
                        });
                    }
                }
            } else if resp.clicked() {
                if e.is_dir {
                    cmd = Some(Cmd::ListPhotos {
                        path: e.full_path.clone(),
                    });
                } else {
                    app.selected_photo = Some(e.full_path.clone());
                    let ctrl = ui.input(|i| i.modifiers.command);
                    if ctrl {
                        if !app.photo_sel.remove(&e.full_path) {
                            app.photo_sel.insert(e.full_path.clone());
                        }
                    } else {
                        app.photo_sel.clear();
                        app.photo_sel.insert(e.full_path.clone());
                    }
                }
            }
            // Drag-to-album: press + move past threshold publishes
            // the payload (selection if this tile is in it, else
            // just this photo); the rail consumes it on release.
            if !e.is_dir {
                let key = e.full_path.clone();
                let pressed = ui
                    .input(|i| i.pointer.button_pressed(egui::PointerButton::Primary));
                if pressed && resp.hovered() {
                    app.drag_origin = ui.input(|i| i.pointer.interact_pos());
                    app.photo_drag_pending = Some(key.clone());
                }
                if app.photo_drag_phone.is_none()
                    && app.photo_drag_pending.as_deref() == Some(key.as_str())
                {
                    let down = ui.input(|i| i.pointer.primary_down());
                    let far = match (
                        app.drag_origin,
                        ui.input(|i| i.pointer.interact_pos()),
                    ) {
                        (Some(o), Some(pos)) => o.distance(pos) > 8.0,
                        _ => false,
                    };
                    if down && far {
                        app.photo_drag_phone = Some(if app.photo_sel.contains(&key) {
                            app.photo_sel.iter().cloned().collect()
                        } else {
                            vec![key.clone()]
                        });
                    }
                }
                if ui.input(|i| i.pointer.any_released()) {
                    app.photo_drag_pending = None;
                }
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new(theme::clip(&e.name, 18))
                    .size(11.0)
                    .color(theme::TEXT_DIM),
            )
            .on_hover_text(&e.full_path);
            if let Some(size) = e.file_size {
                ui.label(
                    RichText::new(theme::fmt_bytes(size))
                        .size(10.0)
                        .color(theme::TEXT_FAINT),
                );
            }
    cmd
}

/// Draw a cached iOS preview letterboxed inside the tile.
fn photo_thumb(ui: &Ui, rect: Rect, tex: &egui::TextureHandle) {
    ui.painter()
        .rect_filled(rect, Rounding::same(6.0), theme::PILL_BG);
    ui.painter().image(
        tex.id(),
        rect,
        theme::cover_uv(rect, tex.size_vec2()),
        Color32::WHITE,
    );
}

fn folder_tile(ui: &Ui, rect: Rect, name: &str) {    let painter = ui.painter();
    painter.rect_filled(rect, Rounding::same(6.0), theme::PILL_BG);
    painter.rect_stroke(
        rect,
        Rounding::same(6.0),
        Stroke::new(1.0, theme::PILL_BORDER),
    );
    icons::paint(
        painter,
        Rect::from_center_size(rect.center() - Vec2::new(0.0, 10.0), Vec2::splat(44.0)),
        Icon::Folder,
        theme::TEXT_DIM,
    );
    painter.text(
        Pos2::new(rect.center().x, rect.bottom() - 26.0),
        Align2::CENTER_CENTER,
        theme::clip(name, 16),
        FontId::proportional(12.0),
        theme::TEXT_BODY,
    );
}

pub(crate) fn play_badge(ui: &Ui, rect: Rect) {
    let c = Pos2::new(rect.right() - 14.0, rect.top() + 14.0);
    ui.painter()
        .circle_filled(c, 9.0, Color32::from_black_alpha(160));
    ui.painter().add(Shape::convex_polygon(
        vec![
            c + Vec2::new(-3.0, -4.5),
            c + Vec2::new(4.5, 0.0),
            c + Vec2::new(-3.0, 4.5),
        ],
        Color32::WHITE,
        Stroke::NONE,
    ));
}

pub(crate) fn is_video(name: &str) -> bool {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(ext.as_str(), "mov" | "mp4" | "m4v" | "avi" | "mkv")
}
