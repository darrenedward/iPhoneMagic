//! # Guided sync wizard (prototype C, as a Music sub-view)
//!
//! The A library stays the default surface. This wizard is the opt-in,
//! new-user path from the rail menu ("Sync wizard") and the Music toolbar:
//! Choose direction -> Preview the diff -> Sync, gated on the same
//! backup acknowledgement as Settings -> Safety. Starting a sync hands off
//! to the shared progress state (`progress::launch`).

use eframe::egui::{
    self, Align, Color32, FontId, Layout, RichText, Rounding, ScrollArea, Sense, Stroke, Ui, Vec2,
};

use crate::gui::icons::{self, Icon};
use crate::gui::settings::SyncDirection;
use crate::gui::theme;
use crate::gui::{FilesApp, MusicView};

pub fn open(app: &mut FilesApp) {
    app.music_view = MusicView::Wizard;
    app.wizard_step = 1;
    app.wizard_dir = app.settings.music_sync_direction;
    app.wizard_artwork = true;
}

pub fn exit(app: &mut FilesApp) {
    app.music_view = MusicView::Library;
    app.wizard_step = 1;
}

pub fn wizard_ui(app: &mut FilesApp, ui: &mut Ui) {
    ScrollArea::vertical()
        .id_source("music_wizard")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width());
            stepper(ui, app.wizard_step);
            ui.add_space(14.0);
            egui::Frame::none()
                .fill(theme::RAIL_BG)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .rounding(Rounding::same(14.0))
                .inner_margin(egui::Margin::same(22.0))
                .show(ui, |ui| match app.wizard_step {
                    1 => step_choose(app, ui),
                    2 => crate::gui::sections::music::wizard_preview::step_preview(app, ui),
                    _ => crate::gui::sections::music::wizard_sync::step_sync(app, ui),
                });
        });
}

pub(crate) fn stepper(ui: &mut Ui, step: u8) {
    ui.horizontal(|ui| {
        for (i, label) in [(1u8, "Choose"), (2, "Preview"), (3, "Sync")] {
            if i > 1 {
                ui.add_space(6.0);
                ui.label(RichText::new("—").color(theme::TEXT_FAINT));
                ui.add_space(6.0);
            }
            let done = step > i;
            let on = step == i;
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
            if ui.is_rect_visible(rect) {
                let fill = if on {
                    theme::ACCENT
                } else if done {
                    theme::OK.gamma_multiply(0.25)
                } else {
                    theme::FIELD_BG
                };
                ui.painter()
                    .circle_filled(rect.center(), 10.0, fill);
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    i.to_string(),
                    FontId::proportional(11.0),
                    if on || done { Color32::WHITE } else { theme::TEXT_FAINT },
                );
            }
            ui.add_space(4.0);
            let color = if on {
                theme::TEXT
            } else if done {
                theme::TEXT_MUTED
            } else {
                theme::TEXT_FAINT
            };
            let mut t = RichText::new(label).size(12.0).color(color);
            if on {
                t = t.strong();
            }
            ui.label(t);
        }
    });
}

pub(crate) fn primary(ui: &mut Ui, label: &str, width: f32) -> egui::Response {
    ui.add_sized(
        [width, 34.0],
        egui::Button::new(RichText::new(label).strong().color(Color32::WHITE))
            .fill(theme::ACCENT)
            .stroke(Stroke::new(1.0, theme::ACCENT_EDGE)),
    )
}

fn step_choose(app: &mut FilesApp, ui: &mut Ui) {
    ui.label(
        RichText::new("Where should the music go?")
            .size(24.0)
            .strong()
            .color(theme::TEXT),
    );
    theme::meta(
        ui,
        "Pick a direction now; you will see every change before anything is written. Transfers are additive — iPhoneMagic never deletes.",
    );
    ui.add_space(16.0);
    theme::section_label(ui, "Direction");
    ui.add_space(6.0);

    let w = ui.available_width();
    let card_w = ((w - 16.0) / 3.0).max(170.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (dir, title, desc, tag) in [
            (
                SyncDirection::LocalToPhone,
                "Computer -> iPhone",
                "Bring new tracks from your Music folder onto the phone.",
                "recommended",
            ),
            (
                SyncDirection::PhoneToLocal,
                "iPhone -> Computer",
                "Copy tracks that only exist on the phone into your library.",
                "archive",
            ),
            (
                SyncDirection::TwoWay,
                "Two-way",
                "Add new files on each side to the other. No removals.",
                "safest",
            ),
        ] {
            if dir_card(ui, dir, title, desc, tag, app.wizard_dir == dir, card_w) {
                app.wizard_dir = dir;
            }
        }
    });

    ui.add_space(16.0);
    theme::section_label(ui, "Source folder");
    ui.add_space(6.0);
    source_row(app, ui);

    ui.add_space(10.0);
    ui.checkbox(
        &mut app.wizard_artwork,
        "Include artwork (converted by the sync engine)",
    );

    ui.add_space(18.0);
    ui.separator();
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        let scanned = app
            .local_scan
            .as_ref()
            .map(|s| format!("additive only · {} files scanned", s.files.len()))
            .unwrap_or_else(|| "additive only".to_string());
        theme::meta(ui, &scanned);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if primary(ui, "Continue", 150.0).clicked() {
                app.settings.music_sync_direction = app.wizard_dir;
                let _ = app.settings.save();
                app.wizard_step = 2;
            }
            if ui.add_sized([150.0, 34.0], egui::Button::new("Back to library")).clicked() {
                exit(app);
            }
        });
    });
}

pub(crate) fn dir_card(
    ui: &mut Ui,
    dir: SyncDirection,
    title: &str,
    desc: &str,
    tag: &str,
    selected: bool,
    width: f32,
) -> bool {
    let stroke = if selected {
        Stroke::new(1.5, theme::ACCENT)
    } else {
        Stroke::new(1.0, theme::BORDER)
    };
    let fill = if selected {
        theme::ACCENT.gamma_multiply(0.08)
    } else {
        theme::FIELD_BG
    };
    let inner = egui::Frame::none()
        .fill(fill)
        .stroke(stroke)
        .rounding(Rounding::same(10.0))
        .inner_margin(egui::Margin::same(12.0))
        .show(ui, |ui| {
            ui.set_max_width(width - 24.0);
            ui.allocate_ui_with_layout(
                Vec2::new(width - 24.0, 88.0),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.horizontal(|ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(Vec2::new(12.0, 14.0), Sense::hover());
                        if ui.is_rect_visible(rect) {
                            if selected {
                                ui.painter().circle_filled(rect.center(), 5.0, theme::ACCENT);
                            } else {
                                ui.painter().circle_stroke(
                                    rect.center(),
                                    5.0,
                                    Stroke::new(1.0, theme::PILL_BORDER_HOVER),
                                );
                            }
                        }
                        ui.label(
                            RichText::new(title)
                                .size(13.0)
                                .strong()
                                .color(theme::TEXT),
                        );
                    });
                    ui.add_space(4.0);
                    theme::meta(ui, desc);
                    ui.add_space(6.0);
                    ui.label(RichText::new(tag).size(11.0).color(theme::ACCENT_HI));
                },
            );
        });
    let id = egui::Id::new(("wizard_dir", format!("{dir:?}")));
    let resp = ui.interact(inner.response.rect, id, Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

fn source_row(app: &mut FilesApp, ui: &mut Ui) {
    egui::Frame::none()
        .fill(theme::FIELD_BG)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .rounding(Rounding::same(10.0))
        .inner_margin(egui::Margin::same(12.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                icons::paint(ui.painter(), rect, Icon::Folder, theme::STAR);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new("Music library").size(12.5).strong().color(theme::TEXT_BODY));
                    let path = if app.settings.music_dir.as_os_str().is_empty() {
                        "not set — browse to your music folder".to_string()
                    } else {
                        app.settings.music_dir.display().to_string()
                    };
                    ui.label(RichText::new(theme::clip(&path, 64)).monospace().size(11.0).color(theme::TEXT_FAINT))
                        .on_hover_text(&path);
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Browse…").clicked() {
                        pick_music_folder(app);
                    }
                });
            });
        });
}

fn pick_music_folder(app: &mut FilesApp) {
    let mut dialog = rfd::FileDialog::new().set_title("Choose music folder");
    let start = app.settings.music_dir.clone();
    if !start.as_os_str().is_empty() {
        dialog = dialog.set_directory(start);
    }
    if let Some(picked) = dialog.pick_folder() {
        app.settings.music_dir = picked;
        let _ = app.settings.save();
        app.local_scan = None;
    }
}

pub(crate) fn tiles<const N: usize>(ui: &mut Ui, tiles: [(&str, String, Color32); N]) {
    let w = ui.available_width();
    let tw = ((w - 8.0 * (N.saturating_sub(1) as f32)) / N.max(1) as f32).max(120.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (label, value, color) in tiles {
            egui::Frame::none()
                .fill(theme::FIELD_BG)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .rounding(Rounding::same(10.0))
                .inner_margin(egui::Margin::same(12.0))
                .show(ui, |ui| {
                    // Pin width (Settings-card trick) so all three tiles match.
                    ui.set_min_width(tw - 24.0);
                    ui.set_max_width(tw - 24.0);
                    ui.label(
                        RichText::new(label.to_uppercase())
                            .size(10.0)
                            .color(theme::TEXT_FAINT),
                    );
                    ui.label(RichText::new(value).size(24.0).strong().color(color));
                });
        }
    });
}

pub(super) fn preflight_rows(app: &FilesApp, ui: &mut Ui) {
    let ffmpeg_ok = {
        let p = &app.settings.ffmpeg_path;
        (!p.is_empty() && std::path::Path::new(p).exists())
            || std::path::Path::new("/usr/bin/ffmpeg").exists()
    };
    let usbmuxd_ok = std::path::Path::new("/var/run/usbmuxd").exists();
    for (ok, label) in [
        (ffmpeg_ok, if ffmpeg_ok { "ffmpeg ready" } else { "ffmpeg not found — artwork conversion needs it" }),
        (usbmuxd_ok, if usbmuxd_ok { "usbmuxd socket present" } else { "usbmuxd socket not found — engine will fail closed" }),
    ] {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(10.0, 16.0), Sense::hover());
            if ui.is_rect_visible(rect) {
                ui.painter().circle_filled(
                    rect.center(),
                    3.5,
                    if ok { theme::OK } else { theme::STAR },
                );
            }
            ui.label(RichText::new(label).size(12.0).color(theme::TEXT_DIM));
        });
        ui.add_space(2.0);
    }
}

