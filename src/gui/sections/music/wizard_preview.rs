//! Wizard step 2: diff preview, pre-flight readout, backup gate.

use eframe::egui::{self, Align, Layout, RichText, Rounding, Sense, Stroke, Ui, Vec2};

use crate::gui::icons::{self, Icon};
use crate::gui::sections::music::scan::{self, LocalFile};
use crate::gui::settings::SyncDirection;
use crate::gui::theme;
use crate::gui::FilesApp;

use super::progress;
use super::wizard::{preflight_rows, primary, tiles};

pub(super) fn step_preview(app: &mut FilesApp, ui: &mut Ui) {
    let dir = app.wizard_dir;
    let counts = app
        .local_scan
        .as_ref()
        .map(|s| scan::counts_for(dir, s))
        .map(|c| (c.add, c.keep))
        .unwrap_or((0, 0));
    let dir_empty = app.settings.music_dir.as_os_str().is_empty();
    let acknowledged = app.settings.acknowledged_backup;
    // Auto-run the read-only sync-engine readiness check once.
    if app.device_check.is_none()
        && !app.device_check_loading
        && !app.device_check_tried
    {
        app.request_device_check();
    }
    let plan = app.plan_summary.clone();
    let (add_n, keep_n) = match &plan {
        // Subset plans only covered add candidates, so their `matched`
        // says nothing about the whole library — keep the scan count.
        Some(p) if p.error.is_none() && !p.subset => (p.additions, p.matched),
        Some(p) if p.error.is_none() => (p.additions, counts.1),
        _ => counts,
    };
    let readiness_blocked = match &app.device_check {
        Some(v) => v["readiness"]["state"].as_str() != Some("synced"),
        None => false,
    };

    ui.label(
        RichText::new("Review before writing")
            .size(24.0)
            .strong()
            .color(theme::TEXT),
    );
    theme::meta(
        ui,
        &format!(
            "{} {} Nothing is removed from either library. {}",
            add_n,
            match dir {
                SyncDirection::LocalToPhone => "tracks will be added to the iPhone.",
                SyncDirection::PhoneToLocal => "tracks will be exported to this computer.",
                SyncDirection::TwoWay => "tracks will change in both directions.",
            },
            if plan.as_ref().map(|p| p.error.is_none()).unwrap_or(false) {
                "Counts from the sync plan."
            } else {
                "Counts matched by title (≈) — fetch the plan for exact numbers."
            },
        ),
    );
    ui.add_space(14.0);
    theme::section_label(ui, "Summary");
    ui.add_space(6.0);
    // Directional split (Prototype A): engine plan count for the
    // computer->phone leg when exact, scan counts otherwise.
    let (local_only_n, phone_only_n) = app
        .local_scan
        .as_ref()
        .map(|s| (s.local_only.len(), s.phone_only.len()))
        .unwrap_or((0, 0));
    let exact_plan = plan.as_ref().map(|p| p.error.is_none() && !p.subset).unwrap_or(false);
    let to_phone = match dir {
        SyncDirection::PhoneToLocal => 0,
        _ if exact_plan => add_n,
        _ => local_only_n,
    };
    let to_computer = match dir {
        SyncDirection::LocalToPhone => 0,
        SyncDirection::PhoneToLocal => {
            if exact_plan { add_n } else { phone_only_n }
        }
        SyncDirection::TwoWay => phone_only_n,
    };
    tiles(
        ui,
        [
            ("To iPhone", to_phone.to_string(), theme::OK),
            ("To computer", to_computer.to_string(), theme::OK),
            ("Already in sync", keep_n.to_string(), theme::TEXT_BODY),
            ("Removed", "0".to_string(), theme::TEXT_FAINT),
        ],
    );

    // Rustunes plan fetch + result.
    if app.plan_loading {
        ui.horizontal(|ui| {
            ui.spinner();
            let label = if app.plan_progress_label.is_empty() {
                "Planning sync…".to_string()
            } else if app.plan_progress_total > 0 {
                format!(
                    "{} ({}/{})",
                    app.plan_progress_label, app.plan_progress_current, app.plan_progress_total
                )
            } else {
                app.plan_progress_label.clone()
            };
            theme::meta(ui, &label);
        });
        if app.plan_progress_total > 0 {
            let frac = (app.plan_progress_current as f32 / app.plan_progress_total as f32)
                .clamp(0.0, 1.0);
            ui.add(
                egui::ProgressBar::new(frac)
                    .desired_width(520.0)
                    .fill(theme::ACCENT),
            );
        }
    } else if let Some(p) = &plan {
        match &p.error {
            Some(e) => {
                ui.label(
                    RichText::new(format!("sync plan failed: {e}"))
                        .size(11.0)
                        .color(theme::STAR),
                );
            }
            None => {
                theme::meta(
                    ui,
                    &format!(
                        "sync plan: {} updates · {} conflicts · {} skipped{}",
                        p.updates, p.conflicts, p.skipped, if p.subset { " · candidates only" } else { "" }
                    ),
                );
                for line in &p.skipped_sample {
                    ui.label(
                        RichText::new(theme::clip(line, 90))
                            .monospace()
                            .size(10.0)
                            .color(theme::TEXT_FAINT),
                    );
                }
            }
        }
    }
    ui.horizontal(|ui| {
        let label = if app.plan_summary.is_some() {
            "Refresh sync plan"
        } else {
            "Fetch sync plan"
        };
        if ui
            .add_enabled(!app.plan_loading, egui::Button::new(label))
            .clicked()
        {
            app.request_plan();
        }
        if app.plan_summary.is_none() && !app.plan_loading {
            theme::meta(ui, "Estimates above until planned.");
        }
    });

    ui.add_space(12.0);
    let rows = sample_rows(app);
    if !rows.is_empty() {
        egui::Frame::none()
            .fill(theme::FIELD_BG)
            .stroke(Stroke::new(1.0, theme::BORDER))
            .rounding(Rounding::same(10.0))
            .inner_margin(egui::Margin::same(6.0))
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width());
                for (title, sub, size) in &rows {
                    ui.horizontal(|ui| {
                        theme::art_tile(ui, 26.0, title);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(
                                RichText::new(theme::clip(title, 52))
                                    .size(12.0)
                                    .color(theme::TEXT_BODY),
                            );
                            ui.label(
                                RichText::new(theme::clip(sub, 52))
                                    .size(11.0)
                                    .color(theme::TEXT_FAINT),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(size.as_str())
                                    .monospace()
                                    .size(11.0)
                                    .color(theme::TEXT_FAINT),
                            );
                        });
                    });
                    ui.add_space(2.0);
                }
            });
        if add_n > rows.len() {
            ui.add_space(4.0);
            theme::meta(ui, &format!("…and {} more.", add_n - rows.len()));
        }
    }

    ui.add_space(12.0);
    preflight_rows(app, ui);
    readiness_rows(app, ui);

    ui.add_space(12.0);
    egui::Frame::none()
        .fill(theme::STAR.gamma_multiply(0.07))
        .stroke(Stroke::new(1.0, theme::STAR.gamma_multiply(0.35)))
        .rounding(Rounding::same(10.0))
        .inner_margin(egui::Margin::same(12.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                icons::paint(ui.painter(), rect, Icon::Shield, theme::STAR);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    let mut ack = app.settings.acknowledged_backup;
                    if ui
                        .checkbox(
                            &mut ack,
                            "I have an independent backup and will test on non-critical data",
                        )
                        .changed()
                    {
                        app.settings.acknowledged_backup = ack;
                        let _ = app.settings.save();
                    }
                    theme::meta(
                        ui,
                        "Required before any write; the same gate as Settings -> Safety.",
                    );
                });
            });
        });

    if let Some(p) = &plan {
        if p.error.is_none() {
            if let Some(first) = &p.first_addition {
                if dir != SyncDirection::PhoneToLocal {
                    ui.add_space(10.0);
                    ui.checkbox(
                        &mut app.fixture_one,
                        &format!("Fixture test — sync only: {first}"),
                    );
                    theme::meta(
                        ui,
                        "First live sync: one track only, additive, verified read-back.",
                    );
                }
            }
        }
    }

    ui.add_space(16.0);
    ui.separator();
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        let hint = if dir_empty {
            "Choose a music folder in step 1 first."
        } else if readiness_blocked {
            "Phone is not ready (see pre-flight above)."
        } else if !acknowledged {
            "Waiting for backup acknowledgement."
        } else {
            "Pre-flight shown above · ready when handlers check out."
        };
        theme::meta(ui, hint);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let can_start = acknowledged && !dir_empty && !readiness_blocked;
            ui.add_enabled_ui(can_start, |ui| {
                if primary(ui, "Start sync", 150.0).clicked() {
                    app.settings.music_sync_direction = dir;
                    let _ = app.settings.save();
                    app.wizard_step = 3;
                    let only = if app.fixture_one {
                        plan.as_ref()
                            .and_then(|p| p.first_addition.clone())
                            .map(|rel| vec![app.settings.music_dir.join(rel)])
                    } else {
                        None
                    };
                    progress::launch(app, dir, Some(add_n), Some(keep_n), only, Vec::new(), Vec::new());
                }
            });
            if ui.add_sized([110.0, 34.0], egui::Button::new("Back")).clicked() {
                app.wizard_step = 1;
            }
        });
    });
}

fn readiness_rows(app: &mut FilesApp, ui: &mut Ui) {
    let (text, color) = match &app.device_check {
        None => {
            if app.device_check_loading {
                ("Checking device…".to_string(), theme::TEXT_DIM)
            } else {
                ("Device check not run yet".to_string(), theme::TEXT_DIM)
            }
        }
        Some(v) => {
            let state = v["readiness"]["state"].as_str().unwrap_or("unclear");
            let uv = v["database"]["user_version"].as_i64().unwrap_or(0);
            let pl = v["database"]["playlists"].as_u64().unwrap_or(0);
            match state {
                "synced" => (
                    format!("Phone ready · schema {uv} · {pl} playlists"),
                    theme::OK,
                ),
                "never_synced" => (
                    "Phone never synced — preparation required first".into(),
                    theme::STAR,
                ),
                "inconsistent" => (
                    "Phone library inconsistent — reconcile before syncing".into(),
                    theme::ERR,
                ),
                "interrupted_sync" => (
                    "Interrupted sync found — reconcile before syncing".into(),
                    theme::STAR,
                ),
                "init_unfinished" => ("Phone init unfinished".into(), theme::STAR),
                _ => (format!("Phone readiness unclear ({state})"), theme::STAR),
            }
        }
    };
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(10.0, 16.0), Sense::hover());
        if ui.is_rect_visible(rect) {
            ui.painter().circle_filled(rect.center(), 3.5, color);
        }
        ui.label(RichText::new(text).size(12.0).color(theme::TEXT_DIM));
        if app.device_check.is_none() && !app.device_check_loading {
            if ui.button("Check device").clicked() {
                app.request_device_check();
            }
        }
    });
    ui.add_space(2.0);
}

fn clean_display(stem: &str) -> String {
    let cut = stem.split(['(', '[']).next().unwrap_or(stem);
    let title = match cut.split_once(" - ") {
        Some((_, rest)) => rest,
        None => cut,
    };
    title.trim().to_string()
}

fn sample_rows(app: &FilesApp) -> Vec<(String, String, String)> {
    let Some(scan) = &app.local_scan else {
        return Vec::new();
    };
    let local_rows = |files: &[LocalFile], take: usize| -> Vec<(String, String, String)> {
        files
            .iter()
            .take(take)
            .map(|f| {
                let stem = f
                    .path
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let folder = f
                    .path
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Music".into());
                (clean_display(&stem), folder, theme::fmt_bytes(f.size))
            })
            .collect()
    };
    let phone_rows = |take: usize| -> Vec<(String, String, String)> {
        let Some(cat) = &app.catalog else {
            return Vec::new();
        };
        scan.phone_only
            .iter()
            .take(take)
            .filter_map(|&i| cat.tracks.get(i))
            .map(|t| {
                (
                    t.title.clone(),
                    format!("{} · iPhone only", t.artist),
                    theme::fmt_bytes(t.file_size),
                )
            })
            .collect()
    };
    match app.wizard_dir {
        SyncDirection::LocalToPhone => local_rows(&scan.local_only, 5),
        SyncDirection::PhoneToLocal => phone_rows(5),
        SyncDirection::TwoWay => {
            let mut v = local_rows(&scan.local_only, 3);
            v.extend(phone_rows(2));
            v
        }
    }
}

