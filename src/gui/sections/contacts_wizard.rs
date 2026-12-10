//! # Contacts sync wizard
//!
//! Guided three-step sync mirroring the Music/Photos wizards:
//! Choose (actions + sources) -> Preview (read-only plan counts,
//! tiles, pre-flight, backup gate) -> Sync (queued actions with
//! elapsed clock, log, cancel). Imports merge additively; writes go
//! to Thunderbird (needs it closed, backed up first) and/or the
//! iPhone. Nothing is deleted silently.

use eframe::egui::{self, Align, Layout, RichText, Rounding, ScrollArea, Stroke, Ui, Vec2};

use crate::contacts::Contact;
use crate::gui::icons::{self, Icon};
use crate::gui::sections::music::wizard::{primary, stepper, tiles};
use crate::gui::settings::{self, ContactsSource};
use crate::gui::theme;
use crate::gui::worker::Cmd;
use crate::gui::FilesApp;

pub fn open(app: &mut FilesApp) {
    app.contacts_wizard_step = 1;
    app.contacts_wizard_busy = false;
    app.contacts_wizard_done = None;
    app.contacts_wizard_log.clear();
    app.contacts_wizard_queue.clear();
    app.contacts_preview_tb = None;
    app.contacts_preview_phone = None;
    app.contacts_preview_error = None;
    app.contacts_tb_blocked = false;
    app.contacts_merge_decisions.clear();
    app.contacts_wizard_merged_in = 0;
}

pub fn exit(app: &mut FilesApp) {
    app.contacts_wizard_step = 0;
    app.contacts_wizard_busy = false;
    app.contacts_wizard_queue.clear();
}

pub fn wizard_ui(
    app: &mut FilesApp,
    ui: &mut Ui,
    state: &std::path::Path,
    tb_book: &Option<std::path::PathBuf>,
) {
    ScrollArea::vertical()
        .id_source("contacts_wizard")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width());
            stepper(ui, app.contacts_wizard_step);
            ui.add_space(14.0);
            egui::Frame::none()
                .fill(theme::RAIL_BG)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .rounding(Rounding::same(14.0))
                .inner_margin(egui::Margin::same(22.0))
                .show(ui, |ui| match app.contacts_wizard_step {
                    1 => step_choose(app, ui, state, tb_book),
                    2 => step_preview(app, ui, state, tb_book),
                    _ => step_sync(app, ui),
                });
        });
}

/// (new, already-present) counts for merging `incoming` into
/// `existing` under the configured mode, computed exactly as the
/// merge itself would (Manual: name-only matches count as new).
fn preview_counts(
    existing: &[Contact],
    incoming: &[Contact],
    mode: crate::contacts::MergeMode,
) -> (usize, usize) {
    let merged = crate::contacts::merge_contacts_mode(existing.to_vec(), incoming.to_vec(), mode);
    let added = merged.len().saturating_sub(existing.len());
    (added, incoming.len().saturating_sub(added))
}

fn log_line(app: &mut FilesApp, msg: String) {
    app.contacts_wizard_log.push(msg);
    if app.contacts_wizard_log.len() > 60 {
        app.contacts_wizard_log.remove(0);
    }
}

/// Apply a preview-cached incoming set to the workspace honoring
/// the configured merge mode and any per-pair review decisions,
/// then persist. Used by the wizard queue for import actions whose
/// preview was already read.
fn apply_reviewed(app: &mut FilesApp, state: &std::path::Path, incoming: Vec<Contact>) {
    let n = incoming.len();
    let merged = match app.settings.contacts_merge_mode {
        crate::contacts::MergeMode::Auto => {
            crate::contacts::merge_contacts(app.contacts.clone(), incoming)
        }
        crate::contacts::MergeMode::Manual => crate::contacts::merge_with_review(
            app.contacts.clone(),
            incoming,
            &app.contacts_merge_decisions,
        ),
    };
    app.contacts = merged;
    app.contacts_loaded = true;
    app.contacts_dirty = false;
    crate::gui::sections::contacts::persist_workspace(app, state);
    log_line(
        app,
        format!("merged {n} incoming ({total} in workspace)", total = app.contacts.len()),
    );
}

fn step_choose(
    app: &mut FilesApp,
    ui: &mut Ui,
    state: &std::path::Path,
    tb_book: &Option<std::path::PathBuf>,
) {
    ui.label(
        RichText::new("Where should the contacts sync?")
            .size(24.0)
            .strong()
            .color(theme::TEXT),
    );
    theme::meta(
        ui,
        "Pick what to include now; you will see every change before anything is written. Imports merge additively — sources are read-only and nothing is deleted silently.",
    );
    ui.add_space(16.0);
    theme::section_label(ui, "Actions");
    ui.add_space(6.0);
    ui.checkbox(&mut app.contacts_wiz_tb, "Import from Thunderbird (merge into workspace)");
    ui.checkbox(&mut app.contacts_wiz_phone, "Import from iPhone (merge into workspace)");
    ui.checkbox(&mut app.contacts_wiz_sync_tb, "Sync workspace to Thunderbird (write-back; needs Thunderbird closed)");
    ui.checkbox(&mut app.contacts_wiz_push_phone, "Push workspace to iPhone (additions/updates)");

    ui.add_space(16.0);
    theme::section_label(ui, "Sources");
    ui.add_space(6.0);
    source_row(app, ui, tb_book);

    ui.add_space(18.0);
    ui.separator();
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        theme::meta(
            ui,
            &format!(
                "additive only · {} in workspace · iPhone {}",
                app.contacts.len(),
                if app.connected { "connected" } else { "not connected" }
            ),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if primary(ui, "Continue", 150.0).clicked() {
                app.contacts_wizard_step = 2;
                app.contacts_wizard_busy = true;
                app.contacts_preview_tb = None;
                app.contacts_preview_phone = None;
                app.contacts_preview_error = None;
                app.send_cmd(Cmd::ContactsPreview {
                    state: state.to_path_buf(),
                    book: if app.contacts_wiz_tb { tb_book.clone() } else { None },
                    read_phone: app.contacts_wiz_phone,
                    udid: app.device_card.as_ref().map(|c| c.udid.clone()),
                });
            }
            if ui.add_sized([150.0, 34.0], egui::Button::new("Back to contacts")).clicked() {
                exit(app);
            }
        });
    });
}

fn source_row(app: &mut FilesApp, ui: &mut Ui, tb_book: &Option<std::path::PathBuf>) {
    egui::Frame::none()
        .fill(theme::FIELD_BG)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .rounding(Rounding::same(10.0))
        .inner_margin(egui::Margin::same(12.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), egui::Sense::hover());
                icons::paint(ui.painter(), rect, Icon::Contacts, theme::STAR);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("Thunderbird address book")
                            .size(12.5)
                            .strong()
                            .color(theme::TEXT_BODY),
                    );
                    let path = match tb_book {
                        Some(p) => p.display().to_string(),
                        None => "not selected — Settings → Contacts picks the actual book".to_string(),
                    };
                    ui.label(
                        RichText::new(theme::clip(&path, 64)).monospace().size(11.0).color(theme::TEXT_FAINT),
                    )
                    .on_hover_text(&path);
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Browse…").clicked() {
                        let picked = rfd::FileDialog::new()
                            .set_title("Choose Thunderbird address book")
                            .add_filter("Address books", &["sqlite", "vcf", "csv"]);
                        if let Some(p) = picked.pick_file() {
                            app.settings.contacts_source = ContactsSource::Thunderbird;
                            app.settings.contacts_book = p;
                            let _ = app.settings.save();
                            app.contacts_wizard_busy = false;
                        }
                    }
                });
            });
        });
}

fn preflight_rows(app: &FilesApp, ui: &mut Ui, tb_book: &Option<std::path::PathBuf>) {
    let mut rows: Vec<(bool, String)> = Vec::new();
    if app.contacts_wiz_phone || app.contacts_wiz_push_phone {
        let usbmuxd_ok = std::path::Path::new("/var/run/usbmuxd").exists();
        rows.push((
            usbmuxd_ok,
            if usbmuxd_ok {
                "usbmuxd socket present".into()
            } else {
                "usbmuxd socket not found — device will not connect".into()
            },
        ));
        rows.push((
            app.connected,
            if app.connected {
                "iPhone connected".into()
            } else {
                "iPhone not connected".into()
            },
        ));
    }
    if app.contacts_wiz_tb || app.contacts_wiz_sync_tb {
        rows.push((
            tb_book.is_some(),
            if tb_book.is_some() {
                "Thunderbird address book selected".into()
            } else {
                "No Thunderbird book selected — Settings → Contacts".into()
            },
        ));
    }
    if app.contacts_wiz_sync_tb {
        let running = crate::contacts::thunderbird_running();
        rows.push((
            !running,
            if running {
                "Thunderbird is still open — close it to enable Start sync".into()
            } else {
                "Thunderbird closed (ready to write its book)".into()
            },
        ));
    }
    for (ok, label) in rows {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(10.0, 16.0), egui::Sense::hover());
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

fn step_preview(
    app: &mut FilesApp,
    ui: &mut Ui,
    state: &std::path::Path,
    tb_book: &Option<std::path::PathBuf>,
) {
    let acknowledged = app.settings.acknowledged_backup;
    let tb_running = crate::contacts::thunderbird_running();
    let plan_ready = (!app.contacts_wiz_tb || app.contacts_preview_tb.is_some())
        && (!app.contacts_wiz_phone || app.contacts_preview_phone.is_some());
    let (added, matched) = {
        let mut a = 0usize;
        let mut m = 0usize;
        if app.contacts_wiz_tb {
            if let Some(list) = &app.contacts_preview_tb {
                let (x, y) = preview_counts(&app.contacts, list, app.settings.contacts_merge_mode);
                a += x;
                m += y;
            }
        }
        if app.contacts_wiz_phone {
            if let Some(list) = &app.contacts_preview_phone {
                let (x, y) = preview_counts(&app.contacts, list, app.settings.contacts_merge_mode);
                a += x;
                m += y;
            }
        }
        (a, m)
    };

    ui.label(
        RichText::new("Review before writing")
            .size(24.0)
            .strong()
            .color(theme::TEXT),
    );
    match (&app.contacts_preview_tb, &app.contacts_preview_phone) {
        (None, None) if app.contacts_wizard_busy => {
            theme::meta(ui, "Reading the selected sources… Nothing is written yet.");
        }
        _ => {
            theme::meta(
                ui,
                &format!(
                    "{added} contact(s) will merge in. Nothing is removed from any source. Counts from the preview read."
                ),
            );
        }
    }
    ui.add_space(14.0);

    if app.contacts_wizard_busy && app.contacts_preview_tb.is_none() && app.contacts_preview_phone.is_none() {
        ui.horizontal(|ui| {
            ui.spinner();
            theme::meta(ui, "Reading Thunderbird / iPhone…");
        });
    } else {
        theme::section_label(ui, "Summary");
        ui.add_space(6.0);
        tiles(
            ui,
            [
                ("Will merge in", added.to_string(), theme::OK),
                ("Already in workspace", matched.to_string(), theme::TEXT_BODY),
                ("Will remove", "0".to_string(), theme::TEXT_FAINT),
            ],
        );
        if app.contacts_wiz_tb {
            if let Some(list) = &app.contacts_preview_tb {
                let (a, m) = preview_counts(&app.contacts, list, app.settings.contacts_merge_mode);
                ui.add_space(6.0);
                theme::meta(ui, &format!("Thunderbird: {} read · {a} new · {m} already present", list.len()));
            }
        }
        if app.contacts_wiz_phone {
            if let Some(list) = &app.contacts_preview_phone {
                let (a, m) = preview_counts(&app.contacts, list, app.settings.contacts_merge_mode);
                ui.add_space(6.0);
                theme::meta(ui, &format!("iPhone: {} read · {a} new · {m} already present", list.len()));
            }
        }
        if let Some(e) = &app.contacts_preview_error {
            ui.add_space(6.0);
            ui.label(RichText::new(format!("preview errors: {e}")).size(11.0).color(theme::STAR));
        }
        if matches!(app.settings.contacts_merge_mode, crate::contacts::MergeMode::Manual) {
            review_sections(app, ui);
        }
        sample_rows(app, ui);
    }

    ui.add_space(12.0);
    preflight_rows(app, ui, tb_book);

    ui.add_space(12.0);
    egui::Frame::none()
        .fill(theme::STAR.gamma_multiply(0.07))
        .stroke(Stroke::new(1.0, theme::STAR.gamma_multiply(0.35)))
        .rounding(Rounding::same(10.0))
        .inner_margin(egui::Margin::same(12.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::hover());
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
                    theme::meta(ui, "Required before any write; the same gate as Settings -> Safety.");
                });
            });
        });

    ui.add_space(16.0);
    ui.separator();
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        let hint = if !acknowledged {
            "Waiting for backup acknowledgement."
        } else if app.contacts_wiz_sync_tb && tb_running {
            "Close Thunderbird to enable Start sync."
        } else if !plan_ready {
            "Waiting for the preview read."
        } else {
            "Pre-flight shown above · ready to sync."
        };
        theme::meta(ui, hint);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let can_start = acknowledged
                && plan_ready
                && !app.contacts_wizard_busy
                && !(app.contacts_wiz_sync_tb && tb_running);
            ui.add_enabled_ui(can_start, |ui| {
                if primary(ui, "Start sync", 150.0).clicked() {
                    start_sync(app, state);
                }
            });
            if ui.add_sized([110.0, 34.0], egui::Button::new("Back")).clicked() {
                app.contacts_wizard_step = 1;
            }
        });
    });
}

/// Manual-mode review: strong matches whose scalar fields conflict
/// get a per-contact choice — Merge (incoming wins, entries union
/// with duplicates skipped), Keep workspace, or Keep separate.
/// Name-only probable matches default to keep-separate unless the
/// user ticks them as the same person (mirrors the Photos wizard's
/// probable-duplicate confirmation). Decisions apply when the
/// wizard's import actions run from the preview cache.
fn review_sections(app: &mut FilesApp, ui: &mut Ui) {
    let mut pairs: Vec<crate::contacts::ReviewPair> = Vec::new();
    if app.contacts_wiz_tb {
        if let Some(list) = &app.contacts_preview_tb {
            pairs.extend(crate::contacts::find_review_pairs(&app.contacts, list));
        }
    }
    if app.contacts_wiz_phone {
        if let Some(list) = &app.contacts_preview_phone {
            pairs.extend(crate::contacts::find_review_pairs(&app.contacts, list));
        }
    }
    let conflicts: Vec<&crate::contacts::ReviewPair> =
        pairs.iter().filter(|p| p.strong).collect();
    let probable: Vec<&crate::contacts::ReviewPair> =
        pairs.iter().filter(|p| !p.strong).collect();
    if conflicts.is_empty() && probable.is_empty() {
        return;
    }

    if !conflicts.is_empty() {
        ui.add_space(14.0);
        theme::section_label(ui, "Conflicts — choose per contact");
        ui.add_space(4.0);
        theme::meta(
            ui,
            "Same person (shared email/phone/UID), but details differ. Merge unions emails/phones and skips duplicates; it never deletes fields from either side.",
        );
        for pair in &conflicts {
            let key = crate::contacts::merge_decision_key(&pair.incoming);
            let existing_name = app
                .contacts
                .iter()
                .find(|c| c.id == pair.existing_id)
                .map(|c| c.display_name.clone())
                .unwrap_or_default();
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!(
                    "{} ↔ {}",
                    theme::clip(&existing_name, 34),
                    theme::clip(&pair.incoming.display_name, 34)
                ))
                .size(12.0)
                .strong()
                .color(theme::TEXT_BODY),
            );
            theme::meta(ui, &format!("differing: {}", pair.differing.join(", ")));
            let current = app.contacts_merge_decisions.get(&key).copied().unwrap_or(0);
            ui.horizontal(|ui| {
                for (val, label) in [
                    (0u8, "Merge (use incoming)"),
                    (1u8, "Keep workspace version"),
                    (2u8, "Keep separate"),
                ] {
                    if ui.radio(current == val, label).clicked() {
                        app.contacts_merge_decisions.insert(key.clone(), val);
                    }
                }
            });
        }
    }

    if !probable.is_empty() {
        ui.add_space(14.0);
        theme::section_label(ui, "Possible duplicates — please confirm");
        ui.add_space(4.0);
        theme::meta(
            ui,
            &format!(
                "{} incoming contact(s) share only a name with a workspace contact — no email/phone/UID in common. Tick = same person: merge (union, duplicates skipped). Unticked = different people: kept separately.",
                probable.len()
            ),
        );
        ui.add_space(6.0);
        egui::Frame::none()
            .fill(theme::FIELD_BG)
            .stroke(Stroke::new(1.0, theme::STAR.gamma_multiply(0.45)))
            .rounding(Rounding::same(10.0))
            .inner_margin(egui::Margin::same(8.0))
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width());
                for pair in &probable {
                    let key = crate::contacts::merge_decision_key(&pair.incoming);
                    let mut same = app.contacts_merge_decisions.get(&key).copied() == Some(0);
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut same, "same person — merge").changed() {
                            if same {
                                app.contacts_merge_decisions.insert(key.clone(), 0);
                            } else {
                                app.contacts_merge_decisions.remove(&key);
                            }
                        }
                        ui.label(
                            RichText::new(theme::clip(&pair.incoming.display_name, 40))
                                .size(12.0)
                                .color(theme::TEXT_BODY),
                        );
                    });
                    ui.add_space(2.0);
                }
            });
    }
}

fn sample_rows(app: &FilesApp, ui: &mut Ui) {
    let mut rows: Vec<(String, String)> = Vec::new();
    if app.contacts_wiz_tb {
        if let Some(list) = &app.contacts_preview_tb {
            for c in list.iter().take(4) {
                rows.push((c.display_name.clone(), "from Thunderbird".into()));
            }
        }
    }
    if app.contacts_wiz_phone {
        if let Some(list) = &app.contacts_preview_phone {
            for c in list.iter().take(4) {
                rows.push((c.display_name.clone(), "from iPhone".into()));
            }
        }
    }
    if rows.is_empty() {
        return;
    }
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
                    ui.label(RichText::new(theme::clip(name, 52)).size(12.0).color(theme::TEXT_BODY));
                    ui.label(RichText::new(theme::clip(sub, 30)).size(11.0).color(theme::TEXT_FAINT));
                });
                ui.add_space(2.0);
            }
        });
}

/// Queue the selected actions (imports first, then writes) and
/// dispatch the first. Later actions chain from `dispatch_next`
/// on each successful completion event.
fn start_sync(app: &mut FilesApp, state: &std::path::Path) {
    crate::gui::sections::contacts::persist_workspace(app, state);
    app.contacts_wizard_merged_in = {
        let mut total = 0usize;
        if app.contacts_wiz_tb {
            if let Some(list) = &app.contacts_preview_tb {
                total += preview_counts(&app.contacts, list, app.settings.contacts_merge_mode).0;
            }
        }
        if app.contacts_wiz_phone {
            if let Some(list) = &app.contacts_preview_phone {
                total += preview_counts(&app.contacts, list, app.settings.contacts_merge_mode).0;
            }
        }
        total
    };
    let mut queue: Vec<u8> = Vec::new();
    if app.contacts_wiz_tb {
        queue.push(1);
    }
    if app.contacts_wiz_phone {
        queue.push(2);
    }
    if app.contacts_wiz_sync_tb {
        queue.push(3);
    }
    if app.contacts_wiz_push_phone {
        queue.push(4);
    }
    app.contacts_wizard_queue = queue;
    app.contacts_wizard_step = 3;
    app.contacts_wizard_busy = true;
    app.contacts_wizard_done = None;
    app.contacts_wizard_log.clear();
    app.contacts_wizard_log.push("starting… (keep the phone connected)".into());
    app.contacts_wizard_started = Some(std::time::Instant::now());
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    app.sync_cancel = Some(cancel);
    dispatch_next(app);
}

/// Action codes: 1 TB import, 2 phone import, 3 TB sync, 4 phone push.
pub(crate) fn dispatch_next(app: &mut FilesApp) {
    let Some(action) = app.contacts_wizard_queue.first().copied() else {
        app.contacts_wizard_busy = false;
        app.contacts_wizard_done = Some("Sync complete — all selected actions finished.".into());
        app.contacts_wizard_log.push("sync complete".into());
        return;
    };
    app.contacts_wizard_queue.remove(0);
    let state = settings::effective_state_dir(&app.settings);
    let udid = app.device_card.as_ref().map(|c| c.udid.clone());
    match action {
        1 => {
            let cached = app.contacts_preview_tb.clone();
            match cached {
                // Preview cache present: apply the reviewed merge
                // locally, then chain to the next queued action.
                Some(list) => {
                    apply_reviewed(app, &state, list);
                    dispatch_next(app);
                }
                None => match crate::gui::settings::resolved_contacts_book(&app.settings) {
                    Some(book) => {
                        app.send_cmd(Cmd::ContactsImportThunderbird {
                            state,
                            book,
                            mode: app.settings.contacts_merge_mode,
                        });
                    }
                    None => fail(app, "Thunderbird import failed: no address book selected".into()),
                },
            }
        }
        2 => {
            let cached = app.contacts_preview_phone.clone();
            match cached {
                Some(list) => {
                    apply_reviewed(app, &state, list);
                    dispatch_next(app);
                }
                None => {
                    app.send_cmd(Cmd::ContactsImportPhone {
                        state,
                        udid,
                        mode: app.settings.contacts_merge_mode,
                        cancel: app.sync_cancel.clone(),
                    });
                }
            }
        }
        3 => {
            if crate::contacts::thunderbird_running() {
                app.contacts_wizard_busy = false;
                app.contacts_wizard_done =
                    Some("failed: Thunderbird is open — close it, then run the wizard again".into());
                app.contacts_wizard_queue.clear();
                app.contacts_tb_blocked = true;
            } else {
                match crate::gui::settings::resolved_contacts_book(&app.settings) {
                    Some(book) => {
                        app.send_cmd(Cmd::ContactsSyncToThunderbird { state, book });
                    }
                    None => fail(app, "Sync to Thunderbird failed: no address book selected".into()),
                }
            }
        }
        _ => {
            app.send_cmd(Cmd::ContactsPushPhone {
                state,
                contacts: app.contacts.clone(),
                deleted: Vec::new(),
                udid,
                cancel: app.sync_cancel.clone(),
            });
        }
    }
}

fn fail(app: &mut FilesApp, msg: String) {
    app.contacts_wizard_busy = false;
    app.contacts_wizard_done = Some(msg);
    app.contacts_wizard_queue.clear();
}

fn step_sync(app: &mut FilesApp, ui: &mut Ui) {
    let running = app.contacts_wizard_busy;
    let done = app.contacts_wizard_done.clone();
    let failed = done.as_deref().map(|d| d.contains("failed")).unwrap_or(false);
    let log: Vec<String> = app.contacts_wizard_log.clone();

    if running {
        ui.label(
            RichText::new("Syncing — contacts")
                .size(24.0)
                .strong()
                .color(theme::TEXT),
        );
        ui.vertical_centered(|ui| {
            ui.add_space(10.0);
            if let Some(t) = app.contacts_wizard_started {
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
                ui.label(RichText::new(last.as_str()).size(11.0).color(theme::TEXT_DIM));
            }
        });
        ui.add_space(14.0);
        log_frame(ui, &log, true, false);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            theme::meta(ui, "Imports merge additively · writes never delete silently.");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_sized([170.0, 34.0], egui::Button::new("Back to contacts")).clicked() {
                    exit(app);
                }
                if ui.add_sized([130.0, 34.0], egui::Button::new("Cancel sync")).clicked() {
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
        tiles(
            ui,
            [
                (
                    "Merged in",
                    app.contacts_wizard_merged_in.to_string(),
                    theme::TEXT_BODY,
                ),
                ("In workspace", app.contacts.len().to_string(), theme::TEXT_BODY),
                ("Removed", "0".to_string(), theme::TEXT_FAINT),
            ],
        );
        ui.add_space(12.0);
        log_frame(ui, &log, false, failed);
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            if primary(ui, "Back to contacts", 170.0).clicked() {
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
                .id_source("contacts_wizard_log")
                .max_height((avail_h * 0.5).clamp(160.0, 420.0))
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(avail_w - 24.0);
                    crate::gui::sections::music::progress::log_lines(ui, log, 200, running, failed);
                });
        });
}
