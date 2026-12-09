//! # Local library view
//!
//! The centre-pane browser for the local music folder, reached from the
//! rail's Local Library rows (Songs / Albums / Artists sort modes,
//! Computer-only filter). Rows come from the cached tag scan; clicking a
//! row selects the file for the inspector.

use eframe::egui::{
    self, Align, Color32, FontId, Layout, RichText, Rounding, ScrollArea, Sense, TextEdit, Ui,
    Vec2,
};

use crate::gui::theme;
use crate::gui::worker::Cmd;
use crate::gui::{FilesApp, MusicView};

use super::super::music_helpers::cell;
use super::scan::{norm, LocalFile};

pub(crate) fn file_title(f: &LocalFile) -> String {
    if let Some(t) = &f.title {
        return t.clone();
    }
    let stem = f
        .path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    clean_display(&stem)
}

pub(crate) fn file_artist(f: &LocalFile) -> String {
    super::scan::fallback_artist(f)
}

pub(crate) fn file_album(f: &LocalFile, root: &std::path::Path) -> String {
    super::scan::fallback_album(f, root)
}

fn clean_display(stem: &str) -> String {
    let cut = stem.split(['(', '[']).next().unwrap_or(stem);
    let title = match cut.split_once(" - ") {
        Some((_, rest)) => rest,
        None => cut,
    };
    title.trim().to_string()
}

/// Embedded front cover of one local file, if it has one.
fn embedded_cover(path: &std::path::Path) -> Option<Vec<u8>> {
    use lofty::prelude::*;
    let tagged = lofty::read_from_path(path).ok()?;
    let tag = tagged.primary_tag()?;
    let pic = tag
        .get_picture_type(lofty::picture::PictureType::CoverFront)
        .or_else(|| tag.pictures().first())?;
    let data = pic.data();
    if data.len() >= 8 {
        Some(data.to_vec())
    } else {
        None
    }
}

/// Album key for the local-cover cache (all tracks of an album share
/// the first cover found among them).
pub(crate) fn cover_key(f: &LocalFile, root: &std::path::Path) -> String {
    format!(
        "{}|{}",
        norm(&file_artist(f)),
        norm(&file_album(f, root))
    )
}

/// Decoded local cover for this file's album. On a cache miss the cover
/// is read + decoded now (callers only invoke this for visible rows);
/// misses are cached as `None` so coverless albums are tried once.
pub(crate) fn local_cover(
    app: &mut FilesApp,
    ctx: &eframe::egui::Context,
    f: &LocalFile,
    root: &std::path::Path,
) -> Option<eframe::egui::TextureHandle> {
    let key = cover_key(f, root);
    if let Some(cached) = app.local_art.get(&key) {
        return cached.clone();
    }
    let tex = embedded_cover(&f.path).and_then(|bytes| {
        let img = image::load_from_memory(&bytes).ok()?;
        let rgba = img.thumbnail(192, 192).to_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        let pixels = eframe::egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
        Some(ctx.load_texture(
            format!("local-art-{key}"),
            pixels,
            eframe::egui::TextureOptions::LINEAR,
        ))
    });
    app.local_art.insert(key, tex.clone());
    tex
}

pub fn local_ui(app: &mut FilesApp, ui: &mut Ui) -> Option<Cmd> {
    // Header: title/subtitle left; sort segment + back right-to-left.
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            theme::h1(ui, "Local Library");
            let subtitle = match &app.local_scan {
                Some(s) => format!(
                    "{} songs · {} albums · {} artists · {}",
                    s.files.len(),
                    s.album_count,
                    s.artist_count,
                    theme::fmt_bytes(s.files.iter().map(|f| f.size).sum())
                ),
                None => "No local folder scanned".to_string(),
            };
            theme::meta(ui, &subtitle);
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if ui
                .add_sized([150.0, 32.0], egui::Button::new("iPhone library"))
                .clicked()
            {
                app.music_view = MusicView::Library;
            }
            for (label, mode, w) in [("Artists", 1u8, 68.0), ("Albums", 2, 72.0), ("Songs", 0, 64.0)] {
                let selected = app.local_sort == mode && !app.local_computer_only;
                let btn = egui::Button::new(RichText::new(label).size(12.0))
                    .fill(if selected {
                        theme::PILL_HOVER
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(if selected {
                        egui::Stroke::new(1.0, theme::PILL_BORDER_HOVER)
                    } else {
                        egui::Stroke::new(1.0, Color32::TRANSPARENT)
                    })
                    .min_size(Vec2::new(w, 30.0));
                if ui.add(btn).clicked() {
                    app.local_sort = mode;
                    app.local_computer_only = false;
                }
            }
        });
    });

    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.add_sized(
            [250.0, 32.0],
            TextEdit::singleline(&mut app.search)
                .hint_text("Search local songs, artists, albums")
                .margin(Vec2::new(10.0, 6.0)),
        );
        if app.local_computer_only {
            if ui
                .button("Computer only ×")
                .on_hover_text("Show all local files")
                .clicked()
            {
                app.local_computer_only = false;
            }
        }
    });
    ui.add_space(10.0);

    let Some(scan) = app.local_scan.clone() else {
        ui.vertical_centered(|ui| {
            theme::meta(ui, "No music folder set — pick one in Settings -> Music.");
        });
        return None;
    };

    let needle = app.search.trim().to_lowercase();
    let mut rows: Vec<&LocalFile> = scan
        .files
        .iter()
        .filter(|f| !app.local_computer_only || !scan.matched_files.contains(&f.path))
        .filter(|f| {
            needle.is_empty()
                || file_title(f).to_lowercase().contains(&needle)
                || file_artist(f).to_lowercase().contains(&needle)
                || file_album(f, &scan.dir).to_lowercase().contains(&needle)
                || f.path.to_string_lossy().to_lowercase().contains(&needle)
        })
        .collect();
    match app.local_sort {
        1 => rows.sort_by(|a, b| {
            file_artist(a)
                .to_lowercase()
                .cmp(&file_artist(b).to_lowercase())
                .then_with(|| file_title(a).to_lowercase().cmp(&file_title(b).to_lowercase()))
        }),
        2 => rows.sort_by(|a, b| {
            file_album(a, &scan.dir)
                .to_lowercase()
                .cmp(&file_album(b, &scan.dir).to_lowercase())
                .then_with(|| file_artist(a).to_lowercase().cmp(&file_artist(b).to_lowercase()))
                .then_with(|| file_title(a).to_lowercase().cmp(&file_title(b).to_lowercase()))
        }),
        _ => rows.sort_by(|a, b| {
            file_title(a)
                .to_lowercase()
                .cmp(&file_title(b).to_lowercase())
                .then_with(|| file_artist(a).to_lowercase().cmp(&file_artist(b).to_lowercase()))
        }),
    }

    // Albums mode is a cover grid (like the phone Albums view), not a
    // sorted table: group the filtered files by album and show cards.
    if app.local_sort == 2 {
        super::local_albums::local_albums_grid(app, ui, &rows, &scan);
        return None;
    }

    ui.horizontal(|ui| {
        theme::section_label(ui, &format!("All local songs · {}", rows.len()));
        if !rows.is_empty() {
            let all_sel = rows
                .iter()
                .all(|f| app.selected_local_many.contains(&f.path));
            let mut all_copy = all_sel;
            if ui.checkbox(&mut all_copy, "Select all").clicked() {
                if all_sel {
                    for f in &rows {
                        app.selected_local_many.remove(&f.path);
                    }
                } else {
                    app.selected_local_many =
                        rows.iter().map(|f| f.path.clone()).collect();
                }
            }
        }
        if app.selected_local_many.len() > 1 {
            ui.label(
                RichText::new(format!("{} selected", app.selected_local_many.len()))
                    .size(11.0)
                    .color(theme::TEXT_DIM),
            );
            if ui.button("Clear").clicked() {
                app.selected_local_many.clear();
            }
        }
    });
    ui.add_space(6.0);

    // Column widths mirror the phone table proportions.
    let avail = ui.available_width();
    let w_title = avail * 0.36;
    let w_artist = avail * 0.24;
    let w_album = avail * 0.24;
    let w_playlist = 118.0;
    let w_size = (avail - 48.0 - w_playlist - w_title - w_artist - w_album).max(60.0);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(8.0);
        let _ = ui.allocate_exact_size(Vec2::new(42.0, 22.0), Sense::hover());
        ui.add_space(2.0);
        let _ = ui.allocate_exact_size(Vec2::new(16.0, 22.0), Sense::hover());
        for (label, w) in [("Title", w_title), ("Artist", w_artist), ("Album", w_album)] {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::hover());
            if ui.is_rect_visible(rect) {
                ui.painter().text(
                    rect.left_center() + Vec2::new(10.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    label.to_uppercase(),
                    FontId::proportional(10.0),
                    theme::TEXT_FAINT,
                );
            }
        }
        {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(w_playlist, 22.0), Sense::hover());
            if ui.is_rect_visible(rect) {
                ui.painter().text(
                    rect.left_center() + Vec2::new(10.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    "PLAYLIST",
                    FontId::proportional(10.0),
                    theme::TEXT_FAINT,
                );
            }
        }
        ui.label(RichText::new("SIZE").size(10.0).color(theme::TEXT_FAINT));
    });
    ui.add_space(4.0);

    ScrollArea::vertical()
        .id_source("local_table")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let queue: Vec<std::path::PathBuf> =
                rows.iter().map(|f| f.path.clone()).collect();
            for (qi, f) in rows.iter().enumerate() {
                local_row(app, ui, f, &scan, w_title, w_artist, w_album, w_playlist, w_size, &queue, qi);
            }
            ui.add_space(12.0);
        });

    None
}

fn local_row(
    app: &mut FilesApp,
    ui: &mut Ui,
    f: &LocalFile,
    scan: &crate::gui::sections::music::scan::LocalScan,
    w_title: f32,
    w_artist: f32,
    w_album: f32,
    w_playlist: f32,
    w_size: f32,
    queue: &[std::path::PathBuf],
    qidx: usize,
) {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 26.0),
        Sense::click_and_drag(),
    );
    let selected = app.selected_local.as_deref() == Some(f.path.as_path());
    let in_multi = app.selected_local_many.contains(&f.path);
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
        let payload: Vec<std::path::PathBuf> =
            if in_multi && app.selected_local_many.len() > 1 {
                app.selected_local_many.iter().cloned().collect()
            } else {
                app.selected_local_many.clear();
                app.selected_local_many.insert(f.path.clone());
                vec![f.path.clone()]
            };
        app.drag_payload = Some(payload);
    }
    if resp.drag_released() {
        app.drag_payload = None;
    }
    // Manual drag fallback (see table.rs): press origin -> threshold -> publish.
    {
        let key = f.path.to_string_lossy().to_string();
        let pressed = ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary));
        if pressed && resp.hovered() {
            let payload: Vec<std::path::PathBuf> =
                if in_multi && app.selected_local_many.len() > 1 {
                    app.selected_local_many.iter().cloned().collect()
                } else {
                    vec![f.path.clone()]
                };
            app.drag_pending = Some((key, payload));
            app.drag_origin = ui.input(|i| i.pointer.interact_pos());
        }
        if app.drag_payload.is_none() {
            if let Some((k, payload)) = app.drag_pending.clone() {
                if k == f.path.to_string_lossy().to_string() {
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
        match app.player.as_mut() {
            Some(player) => {
                if !player.load_files(queue.to_vec(), qidx) {
                    app.status = "couldn't play that file (unsupported format?)".into();
                }
            }
            None => app.status = "no audio output available".into(),
        }
    }
    let row_clicked = resp.clicked();
    let ctrl_click = ui.input(|i| i.modifiers.command);

    let matched = scan.matched_files.contains(&f.path);
    let mut child = ui.child_ui(rect, Layout::left_to_right(Align::Center));
    child.spacing_mut().item_spacing.x = 0.0;
    child.add_space(4.0);
    // Select checkbox: toggles this file in the multi-selection
    // without disturbing the rest (plain row click = single select).
    let mut checked = in_multi;
    let cb_clicked = child
        .allocate_ui_with_layout(
            Vec2::new(20.0, 20.0),
            Layout::left_to_right(Align::Center),
            |ui| ui.checkbox(&mut checked, ""),
        )
        .inner
        .clicked();
    if cb_clicked {
        if !app.selected_local_many.remove(&f.path) {
            app.selected_local_many.insert(f.path.clone());
        }
    } else if row_clicked {
        app.selected_local = Some(f.path.clone());
        app.selected_track = None;
        if ctrl_click {
            if !app.selected_local_many.remove(&f.path) {
                app.selected_local_many.insert(f.path.clone());
            }
        } else {
            app.selected_local_many.clear();
            app.selected_local_many.insert(f.path.clone());
        }
    }
    // Real embedded cover (thumbnailed, cached per album); the gradient
    // placeholder stands in for files with no embedded picture. Only
    // visible rows pay the read/decode, once per album.
    let seed = format!("{}|{}", file_album(f, &scan.dir), file_artist(f));
    let tex = if child.is_rect_visible(rect) {
        let ctx = child.ctx().clone();
        local_cover(app, &ctx, f, &scan.dir)
    } else {
        app.local_art.get(&cover_key(f, &scan.dir)).cloned().flatten()
    };
    theme::art_tile_with(&mut child, 22.0, &seed, tex.as_ref());
    child.add_space(2.0);
    let (dot_rect, _) = child.allocate_exact_size(Vec2::new(16.0, 20.0), Sense::hover());
    if child.is_rect_visible(dot_rect) {
        if matched {
            child
                .painter()
                .circle_filled(dot_rect.center(), 3.5, theme::OK);
        } else {
            child
                .painter()
                .circle_stroke(dot_rect.center(), 3.5, egui::Stroke::new(1.0, theme::STAR));
        }
    }

    let title_color = if selected {
        theme::TEXT
    } else {
        theme::TEXT_BODY
    };
    cell(
        &mut child,
        (w_title - 24.0).max(80.0),
        &theme::clip(&file_title(f), 44),
        FontId::proportional(13.0),
        title_color,
        false,
    );
    cell(
        &mut child,
        w_artist,
        &theme::clip(&file_artist(f), 26),
        FontId::proportional(12.0),
        theme::TEXT_DIM,
        false,
    );
    cell(
        &mut child,
        w_album,
        &theme::clip(&file_album(f, &scan.dir), 30),
        FontId::proportional(12.0),
        theme::TEXT_DIM,
        false,
    );
    super::table::playlist_cell(&mut child, app, w_playlist, Some(&f.path));
    cell(
        &mut child,
        w_size,
        &theme::fmt_bytes(f.size),
        FontId::monospace(11.0),
        theme::TEXT_FAINT,
        true,
    );
}

