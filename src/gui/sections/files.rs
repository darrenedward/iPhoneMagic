//! # Files section
//!
//! Raw AFC browsing — the escape hatch for anything the catalogue doesn't
//! model. Pulls single files off the device and pushes local files back.

use std::path::PathBuf;

use eframe::egui::{
    self, Align, Align2, FontId, Layout, RichText, ScrollArea, Sense, TextEdit, Ui, Vec2,
};

use crate::afc::FsEntry;

use super::super::icons::{self, Icon};
use super::super::worker::Cmd;
use super::super::{theme, FilesApp};

pub const SHORTCUTS: &[(&str, &str)] = &[
    ("/", "root"),
    ("/DCIM", "photos"),
    ("/iTunes_Control/iTunes", "media library"),
    ("/iTunes_Control/Music", "music pool"),
];

pub fn files_ui(app: &mut FilesApp, ui: &mut Ui) -> Option<Cmd> {
    let mut pending = None;

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            theme::h1(ui, "Files");
            theme::meta(
                ui,
                &format!("{} entries · {}", app.entries.len(), app.current_path),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icons::icon_button(ui, Icon::Refresh, "Rescan").clicked() {
                pending = Some(Cmd::Navigate {
                    path: app.current_path.clone(),
                });
            }
        });
    });
    ui.add_space(16.0);

    if !app.connected {
        ui.vertical_centered(|ui| {
            ui.add_space(60.0);
            ui.label(
                RichText::new("Connect a device to browse the filesystem")
                    .size(14.0)
                    .color(theme::TEXT_DIM),
            );
        });
        return pending;
    }

    ui.horizontal(|ui| {
        ui.label(RichText::new("Pull to").size(12.0).color(theme::TEXT_DIM));
        let mut s = app.pull_local_path.to_string_lossy().to_string();
        if ui
            .add_sized([260.0, 26.0], TextEdit::singleline(&mut s))
            .changed()
        {
            app.pull_local_path = PathBuf::from(s);
        }
        if ui.button("Pull").clicked() {
            pending = Some(Cmd::Pull {
                remote: app.current_path.clone(),
                local: app.pull_local_path.clone(),
            });
        }
        if ui.button("Push").clicked() {
            pending = Some(Cmd::Push {
                local: app.push_remote_path.clone(),
                remote_dir: app.current_path.clone(),
            });
        }
    });
    ui.add_space(10.0);

    if app.entries.is_empty() {
        ui.vertical_centered(|ui| {
            ui.add_space(50.0);
            theme::meta(ui, "Empty folder — use a quick path in the left rail.");
        });
    } else {
        let entries = app.entries.clone();
        ScrollArea::vertical()
            .id_source("file_list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for entry in entries.iter() {
                    if let Some(cmd) = file_row(ui, entry) {
                        pending = Some(cmd);
                    }
                }
            });
    }

    pending
}

fn file_row(ui: &mut Ui, entry: &FsEntry) -> Option<Cmd> {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, egui::Rounding::same(4.0), theme::ROW_HOVER);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let (icon, color) = if entry.is_dir {
        (Icon::Folder, theme::TEXT_MUTED)
    } else {
        (Icon::Files, theme::TEXT_FAINT)
    };
    let icon_rect = eframe::egui::Rect::from_center_size(
        eframe::egui::Pos2::new(rect.left() + 16.0, rect.center().y),
        Vec2::splat(15.0),
    );
    icons::paint(ui.painter(), icon_rect, icon, color);

    ui.painter().text(
        eframe::egui::Pos2::new(rect.left() + 34.0, rect.center().y),
        Align2::LEFT_CENTER,
        theme::clip(&entry.name, 60),
        FontId::proportional(12.0),
        if entry.is_dir {
            theme::TEXT_BODY
        } else {
            theme::TEXT_MUTED
        },
    );

    if let Some(size) = entry.file_size {
        if !entry.is_dir {
            ui.painter().text(
                eframe::egui::Pos2::new(rect.right() - 8.0, rect.center().y),
                Align2::RIGHT_CENTER,
                theme::fmt_bytes(size),
                FontId::proportional(11.0),
                theme::TEXT_FAINT,
            );
        }
    }

    let resp = resp.on_hover_text(&entry.full_path);
    if resp.clicked() && entry.is_dir {
        return Some(Cmd::Navigate {
            path: entry.full_path.clone(),
        });
    }
    None
}
