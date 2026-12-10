//! Wizard step 3: live sync state (mirrors the progress window).

use eframe::egui::{self, Align, Layout, RichText, Rounding, Stroke, Ui};

use crate::gui::theme;
use crate::gui::FilesApp;

use super::progress;
use super::wizard::{exit, primary, tiles};

pub(super) fn step_sync(app: &mut FilesApp, ui: &mut Ui) {
    let Some(p) = &app.sync_progress else {
        theme::meta(ui, "No sync running.");
        if primary(ui, "Back to library", 170.0).clicked() {
            exit(app);
        }
        return;
    };
    let running = p.running();
    let failed = p.failed;
    let not_impl = p.not_implemented();
    let elapsed = p.elapsed();
    let result = p.result.clone();
    let add = p.add;
    let keep = p.keep;
    let playlists_sent = p.playlists_sent;
    let prog_current = p.progress_current;
    let prog_total = p.progress_total;
    let prog_label = p.progress_label.clone();
    let log: Vec<String> = p.log.clone();
    let title = p.title();

    if running {
        ui.label(RichText::new(format!("Syncing — {}", progress::dir_phrase(p.dir))).size(24.0).strong().color(theme::TEXT));
        ui.vertical_centered(|ui| {
            ui.add_space(10.0);
            ui.label(RichText::new(elapsed.clone()).monospace().size(34.0).strong().color(theme::TEXT));
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Working — keep the phone connected.").size(12.0).color(theme::TEXT_DIM));
            });
            ui.add_space(8.0);
            if prog_total > 0 {
                let frac = (prog_current as f32 / prog_total as f32).clamp(0.0, 1.0);
                ui.add(
                    egui::ProgressBar::new(frac)
                        .desired_width(ui.available_width())
                        .fill(theme::ACCENT)
                );
                ui.label(
                    RichText::new(format!("{prog_label} · {prog_current}/{prog_total}"))
                        .size(11.0)
                        .color(theme::TEXT_DIM),
                );
            } else {
                ui.add(
                    egui::ProgressBar::new(0.0)
                        .animate(true)
                        .desired_width(ui.available_width())
                        .fill(theme::ACCENT)
                );
                if !prog_label.is_empty() {
                    ui.label(
                        RichText::new(prog_label.as_str())
                            .size(11.0)
                            .color(theme::TEXT_DIM),
                    );
                }
            }
        });
        ui.add_space(14.0);
        log_frame(ui, &log, true, false);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            theme::meta(ui, "Additive only · journaled · resumable in the engine.");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_sized([170.0, 34.0], egui::Button::new("Back to library")).clicked() {
                    exit(app);
                }
                if ui.add_sized([130.0, 34.0], egui::Button::new("Cancel sync")).clicked() {
                    app.cancel_sync();
                }
            });
        });
        let _ = title;
    } else {
        let (heading, color) = if failed {
            ("Sync failed", theme::ERR)
        } else if not_impl {
            ("Not yet implemented", theme::STAR)
        } else {
            ("Sync complete", theme::OK)
        };
        ui.horizontal(|ui| {
            if !failed && !not_impl {
                ui.label(RichText::new("✓").size(24.0).strong().color(theme::OK));
                ui.add_space(4.0);
            }
            ui.label(RichText::new(heading).size(24.0).strong().color(color));
        });
        if let Some(r) = &result {
            theme::meta(ui, r);
        }
        ui.add_space(12.0);
        let mut result_tiles: Vec<(&str, String, egui::Color32)> = vec![
            ("Changed", add.unwrap_or(0).to_string(), theme::TEXT_BODY),
            ("Already in sync", keep.unwrap_or(0).to_string(), theme::TEXT_BODY),
            ("Removed", "0".to_string(), theme::TEXT_FAINT),
        ];
        if let Some(n) = playlists_sent {
            result_tiles.push(("Playlists sent", n.to_string(), theme::OK));
        }
        match result_tiles.len() {
            3 => {
                let [a, b, c] = result_tiles.try_into().unwrap();
                tiles(ui, [a, b, c]);
            }
            _ => {
                let [a, b, c, d] = result_tiles.try_into().unwrap();
                tiles(ui, [a, b, c, d]);
            }
        }
        ui.add_space(12.0);
        log_frame(ui, &log, false, failed);
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            if primary(ui, "Back to library", 170.0).clicked() {
                exit(app);
            }
            if ui.add_sized([190.0, 34.0], egui::Button::new("View progress window")).clicked() {
                if let Some(p) = app.sync_progress.as_mut() {
                    p.open = true;
                }
            }
        });
    }
}

fn log_frame(ui: &mut Ui, log: &[String], running: bool, failed: bool) {
    let avail_w = ui.available_width();
    let avail_h = ui.available_height();
    egui::Frame::none()
        .fill(theme::FIELD_BG)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .rounding(Rounding::same(10.0))
        .inner_margin(egui::Margin::same(12.0))
        .show(ui, |ui| {
            ui.set_min_width(avail_w - 24.0);
            egui::ScrollArea::vertical()
                .id_source("music_wizard_log")
                .max_height((avail_h * 0.5).clamp(160.0, 420.0))
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(avail_w - 24.0);
                    progress::log_lines(ui, log, 200, running, failed);
                });
        });
}
