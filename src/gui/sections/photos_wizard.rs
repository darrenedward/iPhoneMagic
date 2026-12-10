//! # Photos sync wizard
//!
//! Guided three-step directional sync mirroring the Music wizard:
//! Choose (direction + albums) -> Preview (dedupe plan counts) ->
//! Sync (progress log). Additive only: unique files transfer in
//! the chosen direction(s), nothing is deleted on either side,
//! albums travel as local folders under `Albums/<name>/`.

use eframe::egui::{self, Align, Layout, RichText, Rounding, ScrollArea, Sense, Stroke, Ui, Vec2};

use crate::gui::icons::{self, Icon};
use crate::gui::sections::music::wizard::{dir_card, primary, stepper, tiles};
use crate::gui::settings::{self, SyncDirection};
use crate::gui::theme;
use crate::gui::worker::Cmd;
use crate::gui::FilesApp;

pub fn open(app: &mut FilesApp) {
    app.photo_wizard_step = 1;
    app.photo_wizard_busy = false;
    app.photo_wizard_done = None;
    app.photo_wizard_log.clear();
    app.photo_wizard_plan = None;
    app.photo_wizard_probable_ok.clear();
    app.photo_wizard_dir = app.settings.photo_sync_direction;
    app.photo_wizard_include_albums = true;
}

pub fn exit(app: &mut FilesApp) {
    app.photo_wizard_step = 0;
    app.photo_wizard_busy = false;
}

pub fn wizard_ui(app: &mut FilesApp, ui: &mut Ui) {
    ScrollArea::vertical()
        .id_source("photos_wizard")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width());
            stepper(ui, app.photo_wizard_step);
            ui.add_space(14.0);
            egui::Frame::none()
                .fill(theme::RAIL_BG)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .rounding(Rounding::same(14.0))
                .inner_margin(egui::Margin::same(22.0))
                .show(ui, |ui| match app.photo_wizard_step {
                    1 => step_choose(app, ui),
                    2 => step_preview(app, ui),
                    _ => step_sync(app, ui),
                });
        });
}

fn step_choose(app: &mut FilesApp, ui: &mut Ui) {
    ui.label(
        RichText::new("Where should the photos go?")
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
                "Copy photos from your Local Library that aren't on the phone yet.",
                "recommended",
            ),
            (
                SyncDirection::PhoneToLocal,
                "iPhone -> Computer",
                "Download photos that only exist on the phone into your library.",
                "archive",
            ),
            (
                SyncDirection::TwoWay,
                "Two-way",
                "Add new photos on each side to the other. Albums sync as folders.",
                "safest",
            ),
        ] {
            if dir_card(ui, dir, title, desc, tag, app.photo_wizard_dir == dir, card_w) {
                app.photo_wizard_dir = dir;
            }
        }
    });

    ui.add_space(16.0);
    theme::section_label(ui, "Source folder");
    ui.add_space(6.0);
    source_row(app, ui);

    ui.add_space(10.0);
    ui.checkbox(
        &mut app.photo_wizard_include_albums,
        "Include albums (sync as folders under Albums/)",
    );

    ui.add_space(18.0);
    ui.separator();
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        super::photos_local::ensure_local_photos(app);
        let scanned = format!(
            "additive only · {} local files · {} on the phone",
            app.local_photos.len(),
            app.photos.iter().filter(|e| !e.is_dir).count()
        );
        theme::meta(ui, &scanned);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if primary(ui, "Continue", 150.0).clicked() {
                app.settings.photo_sync_direction = app.photo_wizard_dir;
                let _ = app.settings.save();
                app.photo_wizard_step = 2;
                app.photo_wizard_plan = None;
                app.photo_wizard_busy = true;
                let state = settings::effective_state_dir(&app.settings);
                app.send_cmd(Cmd::PhotoSyncPlan {
                    state,
                    photos_dir: app.settings.photos_dir.clone(),
                    dir: app.photo_wizard_dir,
                    include_albums: app.photo_wizard_include_albums,
                });
            }
            if ui
                .add_sized([150.0, 34.0], egui::Button::new("Back to library"))
                .clicked()
            {
                exit(app);
            }
        });
    });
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
                    ui.label(
                        RichText::new("Local library")
                            .size(12.5)
                            .strong()
                            .color(theme::TEXT_BODY),
                    );
                    let path = if app.settings.photos_dir.as_os_str().is_empty() {
                        "not set — browse to your photos folder".to_string()
                    } else {
                        app.settings.photos_dir.display().to_string()
                    };
                    ui.label(
                        RichText::new(theme::clip(&path, 64))
                            .monospace()
                            .size(11.0)
                            .color(theme::TEXT_FAINT),
                    )
                    .on_hover_text(&path);
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Browse…").clicked() {
                        pick_photos_folder(app);
                    }
                });
            });
        });
}

fn pick_photos_folder(app: &mut FilesApp) {
    let mut dialog = rfd::FileDialog::new().set_title("Choose photos folder");
    let start = app.settings.photos_dir.clone();
    if !start.as_os_str().is_empty() {
        dialog = dialog.set_directory(start);
    }
    if let Some(picked) = dialog.pick_folder() {
        app.settings.photos_dir = picked;
        let _ = app.settings.save();
        app.local_photos_dir = Default::default();
    }
}

fn step_preview(app: &mut FilesApp, ui: &mut Ui) {
    let dir = app.photo_wizard_dir;
    let plan = app.photo_wizard_plan.clone();
    let dir_empty = app.settings.photos_dir.as_os_str().is_empty();
    let acknowledged = app.settings.acknowledged_backup;

    ui.label(
        RichText::new("Review before writing")
            .size(24.0)
            .strong()
            .color(theme::TEXT),
    );
    match &plan {
        None => {
            theme::meta(
                ui,
                "Comparing phone and computer… Nothing is removed from either library.",
            );
        }
        Some(p) => {
            let changed = p.pull + p.album_pull + p.push + p.album_push;
            theme::meta(
                ui,
                &format!(
                    "{} {} Nothing is removed from either library. Counts from the sync plan.",
                    changed,
                    match dir {
                        SyncDirection::LocalToPhone =>
                            "photos will be copied to the iPhone.",
                        SyncDirection::PhoneToLocal =>
                            "photos will be downloaded to this computer.",
                        SyncDirection::TwoWay => "photos will change in both directions.",
                    },
                ),
            );
        }
    }
    ui.add_space(14.0);

    match &plan {
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                theme::meta(ui, "Comparing phone and computer…");
            });
        }
        Some(p) => {
            theme::section_label(ui, "Summary");
            ui.add_space(6.0);
            let downloaded = p.pull + p.album_pull;
            let copied = p.push + p.album_push;
            tiles(
                ui,
                [
                    (
                        "Will download",
                        downloaded.to_string(),
                        theme::OK,
                    ),
                    ("Will copy up", copied.to_string(), theme::TEXT_BODY),
                    (
                        "Already in sync",
                        p.skipped_existing.to_string(),
                        theme::TEXT_FAINT,
                    ),
                ],
            );
            if p.album_link > 0 {
                ui.add_space(6.0);
                theme::meta(
                    ui,
                    &format!(
                        "{} existing photo(s) will be linked into albums",
                        p.album_link
                    ),
                );
            }
            if p.skipped_nonpushable > 0 {
                ui.add_space(6.0);
                theme::meta(
                    ui,
                    &format!(
                        "{} local file(s) not copied up yet (unsupported format)",
                        p.skipped_nonpushable
                    ),
                );
            }
            probable_confirmation(app, ui, &p.probable);

            let mut rows: Vec<(String, String)> = Vec::new();
            for s in &p.pull_samples {
                rows.push((s.clone(), "to this computer".to_string()));
            }
            for s in &p.push_samples {
                rows.push((s.clone(), "to iPhone".to_string()));
            }
            if !rows.is_empty() {
                ui.add_space(12.0);
                egui::Frame::none()
                    .fill(theme::FIELD_BG)
                    .stroke(Stroke::new(1.0, theme::BORDER))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(egui::Margin::same(6.0))
                    .show(ui, |ui| {
                        ui.set_max_width(ui.available_width());
                        for (name, sub) in &rows {
                            ui.horizontal(|ui| {
                                theme::art_tile(ui, 26.0, name);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    ui.label(
                                        RichText::new(theme::clip(name, 52))
                                            .size(12.0)
                                            .color(theme::TEXT_BODY),
                                    );
                                    ui.label(
                                        RichText::new(theme::clip(sub, 52))
                                            .size(11.0)
                                            .color(theme::TEXT_FAINT),
                                    );
                                });
                            });
                            ui.add_space(2.0);
                        }
                    });
            }
        }
    }

    ui.add_space(12.0);
    preflight_rows(app, ui);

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

    ui.add_space(16.0);
    ui.separator();
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        let hint = if dir_empty {
            "Choose a photos folder in step 1 first."
        } else if !acknowledged {
            "Waiting for backup acknowledgement."
        } else {
            "Pre-flight shown above · ready when handlers check out."
        };
        theme::meta(ui, hint);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let can_start =
                acknowledged && !dir_empty && app.photo_wizard_plan.is_some() && !app.photo_wizard_busy;
            ui.add_enabled_ui(can_start, |ui| {
                if primary(ui, "Start sync", 150.0).clicked() {
                    app.settings.photo_sync_direction = dir;
                    let _ = app.settings.save();
                    app.photo_wizard_step = 3;
                    app.photo_wizard_busy = true;
                    app.photo_wizard_done = None;
                    app.photo_wizard_log.clear();
                    app.photo_wizard_log
                        .push("starting… (keep the phone connected)".into());
                    app.photo_op_started = Some(std::time::Instant::now());
                    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                    app.sync_cancel = Some(cancel.clone());
                    let state = settings::effective_state_dir(&app.settings);
                    let confirmed: Vec<(std::path::PathBuf, String)> = plan
                        .as_ref()
                        .map(|p| {
                            p.probable
                                .iter()
                                .filter(|c| {
                                    app.photo_wizard_probable_ok.contains(&format!(
                                        "{}|{}",
                                        c.local.display(),
                                        c.phone_remote
                                    ))
                                })
                                .map(|c| (c.local.clone(), c.phone_remote.clone()))
                                .collect()
                        })
                        .unwrap_or_default();
                    app.send_cmd(Cmd::PhotoSync {
                        state,
                        photos_dir: app.settings.photos_dir.clone(),
                        dir,
                        include_albums: app.photo_wizard_include_albums,
                        confirmed,
                        cancel,
                    });
                }
            });
            if ui.add_sized([110.0, 34.0], egui::Button::new("Back")).clicked() {
                app.photo_wizard_step = 1;
            }
        });
    });
}

/// Probable-duplicate confirmation: photos the manifest cannot
/// prove are the same (fingerprint match only). Ticked pairs are
/// linked in the sync memory and not copied; unticked pairs
/// sync normally (both copies kept). Nothing is guessed silently.
fn probable_confirmation(
    app: &mut FilesApp,
    ui: &mut Ui,
    probable: &[crate::gui::worker::ProbableSummary],
) {
    if probable.is_empty() {
        return;
    }
    ui.add_space(14.0);
    theme::section_label(ui, "Possible duplicates — please confirm");
    ui.add_space(4.0);
    theme::meta(
        ui,
        &format!(
            "{} photo(s) below aren't in the sync memory (manifest), but look like the same photo on both sides. Ticked = same photo: link them, don't copy. Unticked = different photos: sync both copies.",
            probable.len()
        ),
    );
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.button("Tick all unambiguous").clicked() {
            for c in probable.iter().filter(|c| !c.ambiguous) {
                app.photo_wizard_probable_ok
                    .insert(format!("{}|{}", c.local.display(), c.phone_remote));
            }
        }
        if ui.button("Clear all").clicked() {
            app.photo_wizard_probable_ok.clear();
        }
    });
    ui.add_space(6.0);
    egui::Frame::none()
        .fill(theme::FIELD_BG)
        .stroke(Stroke::new(1.0, theme::STAR.gamma_multiply(0.45)))
        .rounding(Rounding::same(10.0))
        .inner_margin(egui::Margin::same(8.0))
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width());
            ScrollArea::vertical()
                .id_source("probable_matches")
                .max_height(220.0)
                .show(ui, |ui| {
                    ui.set_max_width(ui.available_width());
                    for c in probable {
                        let key = format!("{}|{}", c.local.display(), c.phone_remote);
                        let mut on = app.photo_wizard_probable_ok.contains(&key);
                        ui.horizontal(|ui| {
                            if ui.checkbox(&mut on, "same photo").changed() {
                                if on {
                                    app.photo_wizard_probable_ok.insert(key.clone());
                                } else {
                                    app.photo_wizard_probable_ok.remove(&key);
                                }
                            }
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.label(
                                    RichText::new(format!(
                                        "{}  →  {}",
                                        theme::clip(&c.local_name, 34),
                                        theme::clip(&c.phone_name, 34)
                                    ))
                                    .size(12.0)
                                    .color(theme::TEXT_BODY),
                                );
                                ui.label(
                                    RichText::new(&c.reason)
                                        .size(11.0)
                                        .color(if c.ambiguous {
                                            theme::STAR
                                        } else {
                                            theme::TEXT_FAINT
                                        }),
                                );
                            });
                        });
                        ui.add_space(3.0);
                    }
                });
        });
}

fn preflight_rows(app: &FilesApp, ui: &mut Ui) {
    let usbmuxd_ok = std::path::Path::new("/var/run/usbmuxd").exists();
    for (ok, label) in [
        (
            usbmuxd_ok,
            if usbmuxd_ok {
                "usbmuxd socket present"
            } else {
                "usbmuxd socket not found — device will not connect"
            },
        ),
        (
            app.connected,
            if app.connected {
                "iPhone connected"
            } else {
                "iPhone not connected"
            },
        ),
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

fn step_sync(app: &mut FilesApp, ui: &mut Ui) {
    let running = app.photo_wizard_busy;
    let done = app.photo_wizard_done.clone();
    let failed = done
        .as_deref()
        .map(|d| d.contains("failed"))
        .unwrap_or(false);
    let log: Vec<String> = app.photo_wizard_log.clone();
    let plan_counts = app
        .photo_wizard_plan
        .as_ref()
        .map(|p| (p.pull + p.album_pull, p.push + p.album_push, p.skipped_existing));

    if running {
        ui.label(
            RichText::new(format!(
                "Syncing — {}",
                crate::gui::sections::music::progress::dir_phrase(app.photo_wizard_dir)
            ))
            .size(24.0)
            .strong()
            .color(theme::TEXT),
        );
        ui.vertical_centered(|ui| {
            ui.add_space(10.0);
            if let Some(t) = app.photo_op_started {
                let secs = t.elapsed().as_secs();
                ui.label(
                    RichText::new(format!("{}:{:02}", secs / 60, secs % 60))
                        .monospace()
                        .size(34.0)
                        .strong()
                        .color(theme::TEXT),
                );
            }
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Working — keep the phone connected.")
                        .size(12.0)
                        .color(theme::TEXT_DIM),
                );
            });
            ui.add_space(8.0);
            ui.add(
                egui::ProgressBar::new(0.0)
                    .animate(true)
                    .desired_width(ui.available_width())
                    .fill(theme::ACCENT),
            );
            if let Some(last) = log.last() {
                ui.label(
                    RichText::new(last.as_str())
                        .size(11.0)
                        .color(theme::TEXT_DIM),
                );
            }
        });
        ui.add_space(14.0);
        log_frame(ui, &log, true, false);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            theme::meta(ui, "Additive only — nothing is deleted on either side.");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_sized([170.0, 34.0], egui::Button::new("Back to library"))
                    .clicked()
                {
                    exit(app);
                }
                if ui
                    .add_sized([130.0, 34.0], egui::Button::new("Cancel sync"))
                    .clicked()
                {
                    app.cancel_sync();
                }
            });
        });
    } else {
        let (heading, color) = if failed {
            ("Sync failed", theme::ERR)
        } else {
            ("Sync complete", theme::OK)
        };
        ui.label(RichText::new(heading).size(24.0).strong().color(color));
        if let Some(d) = &done {
            theme::meta(ui, d);
        }
        ui.add_space(12.0);
        if let Some((dl, up, keep)) = plan_counts {
            tiles(
                ui,
                [
                    ("Downloaded", dl.to_string(), theme::TEXT_BODY),
                    ("Copied up", up.to_string(), theme::TEXT_BODY),
                    ("Already in sync", keep.to_string(), theme::TEXT_FAINT),
                ],
            );
            ui.add_space(12.0);
        }
        log_frame(ui, &log, false, failed);
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            if primary(ui, "Back to library", 170.0).clicked() {
                exit(app);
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
                .id_source("photos_wizard_log")
                .max_height((avail_h * 0.5).clamp(160.0, 420.0))
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(avail_w - 24.0);
                    crate::gui::sections::music::progress::log_lines(ui, log, 200, running, failed);
                });
        });
}
