//! # Local photo library view
//!
//! Centre-pane browser for the local photos folder (Settings ->
//! Photos directory). Files are offered newest-first with real
//! thumbnails; clicking toggles selection for push-to-phone, and
//! double-clicking opens the viewer. HEIC files can't be decoded
//! by the image crate, so they show the gradient placeholder like
//! videos do.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use eframe::egui::{
    self, Align, Color32, Layout, Pos2, Rect, RichText, Rounding, ScrollArea, Sense, Ui, Vec2,
};

use crate::gui::theme;
use crate::gui::worker::Cmd;
use crate::gui::FilesApp;

use std::os::unix::fs::MetadataExt;

use super::photos::{is_video, play_badge, TILE};

#[derive(Clone, Debug)]
pub struct LocalPhoto {
    pub path: PathBuf,
    pub size: u64,
    /// Inode (0 = unknown): identical for hard-linked album copies.
    pub inode: u64,
    pub mtime: Option<SystemTime>,
    pub is_video: bool,
    /// Folder relative to the local root ("" = root itself).
    pub folder: String,
}

const PHOTO_EXTS: [&str; 9] = [
    "jpg", "jpeg", "png", "heic", "heif", "gif", "mov", "mp4", "m4v",
];

fn is_photo_name(name: &str) -> bool {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    PHOTO_EXTS.contains(&ext.as_str())
}

/// Recursively scan a local folder for photos/videos, newest first.
pub fn scan_local_photos(root: &Path) -> Vec<LocalPhoto> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            let name = entry.file_name().to_string_lossy().to_string();
            if ft.is_dir() {
                if !name.starts_with('.') {
                    stack.push(path);
                }
                continue;
            }
            if !ft.is_file() || !is_photo_name(&name) {
                continue;
            }
            let md = entry.metadata().ok();
            let folder = path
                .parent()
                .and_then(|p| p.strip_prefix(root).ok())
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            out.push(LocalPhoto {
                is_video: is_video(&name),
                inode: md.as_ref().map(|m| m.ino()).unwrap_or(0),
                size: md.as_ref().map(|m| m.len()).unwrap_or(0),
                mtime: md.and_then(|m| m.modified().ok()),
                folder,
                path,
            });
        }
    }
    out.sort_by(|a, b| {
        b.mtime
            .cmp(&a.mtime)
            .then_with(|| b.path.cmp(&a.path))
    });
    out
}

/// Unique (all, photos, videos, bytes) counts: hard-linked album copies
/// share an inode with their Photos/ original and count once.
/// Entries with unknown inode (0) always count. Every unique item is
/// either a photo or a video, so photos + videos == all.
pub(crate) fn unique_media_counts(photos: &[LocalPhoto]) -> (usize, usize, usize, u64) {
    let mut seen: std::collections::HashSet<u64> = Default::default();
    let (mut all, mut stills, mut videos, mut bytes) = (0usize, 0usize, 0usize, 0u64);
    for p in photos {
        if p.inode != 0 && !seen.insert(p.inode) {
            continue;
        }
        all += 1;
        bytes += p.size;
        if p.is_video {
            videos += 1;
        } else {
            stills += 1;
        }
    }
    (all, stills, videos, bytes)
}

/// (Re)scan when the configured local photos directory changes.
pub(crate) fn ensure_local_photos(app: &mut FilesApp) {
    let dir = app.settings.photos_dir.clone();
    if app.local_photos_dir != dir {
        app.local_photos_dir = dir.clone();
        app.local_photos = if dir.as_os_str().is_empty() {
            Vec::new()
        } else {
            scan_local_photos(&dir)
        };
        app.selected_local_photos.clear();
        app.photo_local_viewer = None;
        app.photo_local_viewer_tex = None;
    }
}

/// Decoded thumbnail for a local still (videos and undecodable
/// formats like HEIC fall back to the placeholder). Cached.
fn local_thumb(
    app: &mut FilesApp,
    ctx: &egui::Context,
    path: &Path,
    max: u32,
) -> Option<eframe::egui::TextureHandle> {
    if let Some(tex) = app.local_photo_thumbs.get(path) {
        return Some(tex.clone());
    }
    if app.local_photo_thumbs_tried.contains(path) {
        return None;
    }
    app.local_photo_thumbs_tried.insert(path.to_path_buf());
    let ffmpeg = if app.settings.ffmpeg_path.is_empty() {
        "ffmpeg".to_string()
    } else {
        app.settings.ffmpeg_path.clone()
    };
    // Videos: poster frame straight via ffmpeg — never read the
    // whole (possibly huge) file into memory just for a thumbnail.
    let img = if is_video(&path.to_string_lossy()) {
        let jpeg = super::photos_overlays::ffmpeg_jpeg(&ffmpeg, path)?;
        image::load_from_memory(&jpeg).ok()?
    } else {
        let data = std::fs::read(path).ok()?;
        // The image crate has no HEIF decoder; fall back to ffmpeg
        // (already required by the app for artwork) for HEIC/HEIF.
        match image::load_from_memory(&data) {
            Ok(img) => img,
            Err(_) => {
                let jpeg = super::photos_overlays::ffmpeg_jpeg(&ffmpeg, path)?;
                image::load_from_memory(&jpeg).ok()?
            }
        }
    };
    let rgba = img.thumbnail(max, max).to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let pixels = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    let tex = ctx.load_texture(
        format!("local-photo-{}-{max}", path.display()),
        pixels,
        egui::TextureOptions::LINEAR,
    );
    app.local_photo_thumbs.insert(path.to_path_buf(), tex.clone());
    Some(tex)
}

pub fn local_ui(app: &mut FilesApp, ui: &mut Ui) -> Option<Cmd> {
    ensure_local_photos(app);

    if app.photo_local_viewer.is_some() {
        local_viewer_ui(app, ui);
        return None;
    }

    let dir = app.settings.photos_dir.clone();
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            theme::h1(ui, "Local Library");
            let subtitle = if dir.as_os_str().is_empty() {
                "No local photos directory set".to_string()
            } else {
                let (unique_all, unique_photos, unique_videos, unique_bytes) =
                    unique_media_counts(&app.local_photos);
                format!(
                    "{} items · {} photos · {} videos · {} · {}",
                    unique_all,
                    unique_photos,
                    unique_videos,
                    theme::fmt_bytes(unique_bytes),
                    dir.display()
                )
            };
            theme::meta(ui, &subtitle);
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("iPhone library").clicked() {
                app.photo_local = false;
            }
            let n = app.selected_local_photos.len();
            let label = format!("Push selected ({n}) to phone");
            if ui.add_enabled(n > 0, egui::Button::new(label)).clicked() {
                let mut files: Vec<PathBuf> =
                    app.selected_local_photos.iter().cloned().collect();
                files.sort();
                app.send_cmd(Cmd::PhotoPush {
                    state: crate::gui::settings::effective_state_dir(&app.settings),
                    files,
                });
                app.status = "pushing photos…".into();
            }
        });
    });

    // Kind filter chips (same field as the phone grid).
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
                    egui::Stroke::new(1.0, theme::PILL_BORDER_HOVER)
                } else {
                    egui::Stroke::new(1.0, Color32::TRANSPARENT)
                });
            if ui.add(btn).clicked() {
                app.photo_kind = kind;
            }
        }
    });
    ui.add_space(14.0);

    if dir.as_os_str().is_empty() {
        ui.label(
            RichText::new("No local photos directory set — Settings -> Photos.")
                .size(13.0)
                .color(theme::TEXT_DIM),
        );
        return None;
    }
    if app.local_photos.is_empty() {
        ui.label(
            RichText::new(format!("No photos found under {}", dir.display()))
                .size(13.0)
                .color(theme::TEXT_DIM),
        );
        return None;
    }

    let photos: Vec<LocalPhoto> = app
        .local_photos
        .iter()
        .filter(|p| match app.photo_kind {
            1 => !p.is_video,
            2 => p.is_video,
            _ => true,
        })
        .cloned()
        .collect();

    theme::section_label(ui, &format!("Photos · {}", photos.len()));
    ui.add_space(6.0);

    ScrollArea::vertical()
        .id_source("local_photo_grid")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Manual row chunking (see photos.rs): wrapped flow
            // misaligned each row's first tile.
            let cols = (((ui.available_width() + 6.0) / (TILE + 6.0)).floor() as usize).max(1);
            for row in photos.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 12.0);
                    for photo in row {
                        local_tile(app, ui, photo);
                    }
                });
                ui.add_space(12.0);
            }
        });

    None
}

fn local_tile(app: &mut FilesApp, ui: &mut Ui, p: &LocalPhoto) {
    // Exact outer rect + child_ui (see photos.rs tile): avoids the
    // allocate_ui_with_layout first-in-row misalignment.
    let (outer, _) =
        ui.allocate_exact_size(Vec2::new(TILE, TILE + 36.0), Sense::hover());
    let mut ui = ui.child_ui(outer, Layout::top_down(Align::LEFT));
    ui.set_max_width(TILE);
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(TILE), Sense::click());
            let selected = app.selected_local_photos.contains(&p.path);
            if ui.is_rect_visible(rect) {
                let tex = {
                    let ctx = ui.ctx().clone();
                    local_thumb(app, &ctx, &p.path, 256)
                };
                match &tex {
                    Some(tex) => {
                        let painter = ui.painter();
                        painter.rect_filled(rect, Rounding::same(6.0), theme::PILL_BG);
                        painter.image(
                            tex.id(),
                            rect,
                            theme::cover_uv(rect, tex.size_vec2()),
                            Color32::WHITE,
                        );
                    }
                    None => {
                        theme::paint_art(ui.painter(), rect, &p.path.to_string_lossy(), Rounding::same(6.0));
                    }
                }
                if p.is_video {
                    play_badge(&ui, rect);
                }
                if selected {
                    ui.painter().rect_stroke(
                        rect.expand(2.0),
                        Rounding::same(8.0),
                        egui::Stroke::new(2.0, theme::ACCENT_HI),
                    );
                }
            }
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.double_clicked() {
                app.photo_local_viewer = Some(p.path.clone());
                app.photo_local_viewer_tex = None;
            } else if resp.clicked() {
                if !app.selected_local_photos.remove(&p.path) {
                    app.selected_local_photos.insert(p.path.clone());
                }
            }
            // Drag-to-album publishing (selection if dragged tile
            // is in it, else just that file); rail consumes on drop.
            {
                let key = p.path.clone();
                let pressed = ui
                    .input(|i| i.pointer.button_pressed(egui::PointerButton::Primary));
                if pressed && resp.hovered() {
                    app.drag_origin = ui.input(|i| i.pointer.interact_pos());
                    app.photo_drag_local_pending = Some(key.clone());
                }
                if app.photo_drag_local_files.is_none()
                    && app.photo_drag_local_pending.as_deref() == Some(key.as_path())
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
                        app.photo_drag_local_files =
                            Some(if app.selected_local_photos.contains(&key) {
                                app.selected_local_photos.iter().cloned().collect()
                            } else {
                                vec![key.clone()]
                            });
                    }
                }
                if ui.input(|i| i.pointer.any_released()) {
                    app.photo_drag_local_pending = None;
                }
            }
            ui.add_space(4.0);
            let name = p
                .path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            ui.label(
                RichText::new(theme::clip(&name, 18))
                    .size(11.0)
                    .color(theme::TEXT_DIM),
            )
            .on_hover_text(p.path.display().to_string());
            ui.label(
                RichText::new(theme::fmt_bytes(p.size))
                    .size(10.0)
                    .color(theme::TEXT_FAINT),
            );
}

fn local_viewer_ui(app: &mut FilesApp, ui: &mut Ui) {
    let Some(path) = app.photo_local_viewer.clone() else {
        return;
    };
    let info = app.local_photos.iter().find(|p| p.path == path).cloned();
    let (name, size, video) = match &info {
        Some(p) => (
            p.path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            Some(p.size),
            p.is_video,
        ),
        None => (path.display().to_string(), None, is_video(&path.to_string_lossy())),
    };

    ui.horizontal(|ui| {
        if ui.button("← All local photos").clicked() {
            super::photos_overlays::stop_video(app);
            app.photo_local_viewer = None;
            app.photo_local_viewer_tex = None;
        }
        ui.add_space(8.0);
        ui.label(
            RichText::new(&name)
                .size(14.0)
                .strong()
                .color(theme::TEXT_BODY),
        );
        if let Some(n) = size {
            ui.label(
                RichText::new(theme::fmt_bytes(n))
                    .size(11.0)
                    .color(theme::TEXT_DIM),
            );
        }
    });
    ui.add_space(10.0);

    if video {
        // Embedded playback: poster frame until Play, then live
        // decoded frames with play/pause/seek controls.
        let mine = super::photos_overlays::session_is(app, &name);
        if app.video_source.is_some() && !mine {
            // Stale session from another video: stop it so this
            // viewer's Play starts the right file.
            super::photos_overlays::stop_video(app);
        }
        let poster = local_thumb(app, ui.ctx(), &path, 1280);
        let tex = (if mine { app.video_tex.clone() } else { None }).or(poster);
        match tex {
            Some(tex) => {
                // Reserve room for the Play/controls row below.
                let avail = Vec2::new(
                    ui.available_size().x,
                    (ui.available_size().y - 64.0).max(50.0),
                );
                let (rect, _) = ui.allocate_exact_size(avail, Sense::hover());
                let size = tex.size_vec2();
                let scale = (avail.x / size.x).min(avail.y / size.y);
                let draw = Rect::from_center_size(rect.center(), size * scale);
                let painter = ui.painter();
                painter.rect_filled(draw, Rounding::same(6.0), theme::PILL_BG);
                painter.image(
                    tex.id(),
                    draw,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            None => {
                theme::meta(ui, "No poster frame available for this video.");
            }
        }
        ui.add_space(8.0);
        if mine {
            super::photos_overlays::video_controls(app, ui);
        } else if ui.button("▶ Play video").clicked() {
            super::photos_overlays::start_embedded(app, path.clone());
        }
        return;
    }

    let tex = match &app.photo_local_viewer_tex {
        Some((p, tex)) if *p == path => Some(tex.clone()),
        _ => {
            let loaded = local_thumb(app, ui.ctx(), &path, 1280);
            app.photo_local_viewer_tex = loaded.map(|t| (path.clone(), t));
            app.photo_local_viewer_tex.as_ref().map(|(_, t)| t.clone())
        }
    };
    match tex {
        Some(tex) => {
            let avail = ui.available_size();
            let (rect, _) = ui.allocate_exact_size(avail, Sense::hover());
            let size = tex.size_vec2();
            let scale = (avail.x / size.x).min(avail.y / size.y);
            let draw = Rect::from_center_size(rect.center(), size * scale);
            let painter = ui.painter();
            painter.rect_filled(draw, Rounding::same(6.0), theme::PILL_BG);
            painter.image(
                tex.id(),
                draw,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => {
            theme::meta(ui, "Preview unavailable for this file (HEIC needs the device preview).");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lp(inode: u64, is_video: bool, size: u64) -> LocalPhoto {
        LocalPhoto {
            path: PathBuf::from(format!("/{inode}")),
            size,
            inode,
            mtime: None,
            is_video,
            folder: String::new(),
        }
    }

    #[test]
    fn photos_plus_videos_equals_all_unique() {
        let photos = vec![
            lp(1, false, 10),
            lp(2, false, 20),
            lp(3, true, 30),
            lp(1, false, 10), // hard-linked album copy of inode 1: deduped
            lp(0, true, 40),  // unknown inode always counts
        ];
        let (all, stills, videos, bytes) = unique_media_counts(&photos);
        assert_eq!((all, stills, videos, bytes), (4, 2, 2, 100));
        assert_eq!(stills + videos, all);
    }
}
