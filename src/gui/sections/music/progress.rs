//! # Music sync progress window
//!
//! One shared `SyncProgress` state drives both entry points: the floating
//! progress window (launched from the A header or Settings) and step 3 of the
//! guided wizard. The worker reports start lines via `Event::Message` and
//! completion via `Event::MusicImportDone`; rustunes itself exposes no
//! per-file progress callback, so the bar is an honest indeterminate
//! animation with elapsed time and the live message log — not a fake %.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText, ScrollArea, Stroke, Ui};

use crate::gui::settings::{effective_state_dir, effective_usbmuxd_socket, SyncDirection};
use crate::gui::theme;
use crate::gui::FilesApp;

pub struct SyncProgress {
    pub dir: SyncDirection,
    pub source: PathBuf,
    pub started: Instant,
    pub log: Vec<String>,
    pub result: Option<String>,
    pub failed: bool,
    /// Elapsed time frozen when the main transfer finished.
    pub finished: Option<Duration>,
    pub add: Option<usize>,
    pub keep: Option<usize>,
    pub open: bool,
    /// Live rustunes progress (from Engine observer events).
    pub fixture: bool,
    pub progress_current: usize,
    pub progress_total: usize,
    pub progress_label: String,
    pub progress_phase: String,
    /// Local playlists sent to the phone after this sync (if any).
    pub playlists_sent: Option<usize>,
}

impl SyncProgress {
    pub fn running(&self) -> bool {
        self.result.is_none()
    }

    pub fn elapsed(&self) -> String {
        // Freeze at completion: after MusicImportDone the panel
        // stays open during the catalogue reload + playlist push,
        // and a still-ticking timer reads as "not done yet".
        fmt_elapsed(self.finished.unwrap_or_else(|| self.started.elapsed()))
    }

    pub fn title(&self) -> &'static str {
        match self.dir {
            SyncDirection::LocalToPhone => "Syncing to iPhone",
            SyncDirection::PhoneToLocal => "Exporting to Linux",
            SyncDirection::TwoWay => "Syncing both ways",
        }
    }

    pub fn not_implemented(&self) -> bool {
        self.result
            .as_deref()
            .map(|r| r.contains("not yet implemented"))
            .unwrap_or(false)
    }
}

pub fn fmt_elapsed(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}", s / 60, s % 60)
}

pub fn is_running(app: &FilesApp) -> bool {
    app.sync_progress.as_ref().map(|p| p.running()).unwrap_or(false)
}

/// Queue a music sync from current settings, open the progress window, and
/// remember the direction/counts for the summary. Returns immediately; the
/// blocking work happens in the worker thread.
pub fn launch(
    app: &mut FilesApp,
    dir: SyncDirection,
    add: Option<usize>,
    keep: Option<usize>,
    only: Option<Vec<PathBuf>>,
    removals: Vec<u64>,
    exclude: Vec<PathBuf>,
) {
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    app.sync_cancel = Some(cancel.clone());
    app.pending_playlist_push = false;
    let s = &app.settings;
    let cmd = crate::gui::worker::Cmd::ImportMusic {
        source: s.music_dir.clone(),
        state: effective_state_dir(s),
        host_name: s.rustunes_host_name.clone(),
        udid: s.udid_opt(),
        socket: effective_usbmuxd_socket(s),
        direction: dir,
        cancel,
        only: only.clone(),
        removals,
        exclude,
    };
    app.sync_progress = Some(SyncProgress {
        dir,
        source: s.music_dir.clone(),
        started: Instant::now(),
        log: vec![format!("queued: {}", dir_phrase(dir))],
        result: None,
        failed: false,
        finished: None,
        add,
        keep,
        open: true,
        fixture: only.is_some(),
        progress_current: 0,
        progress_total: 0,
        progress_label: String::new(),
        progress_phase: String::new(),
        playlists_sent: None,
    });
    app.send_cmd(cmd);
}

pub fn dir_phrase(dir: SyncDirection) -> &'static str {
    match dir {
        SyncDirection::LocalToPhone => "computer -> iPhone",
        SyncDirection::PhoneToLocal => "iPhone -> computer",
        SyncDirection::TwoWay => "both ways (additive)",
    }
}

/// In-panel sync progress card, shown in place of the library views while
/// a sync is running or awaiting dismissal. (Wizard step 3 mirrors the
/// same state in its own panel.)
pub fn panel(app: &mut FilesApp, ui: &mut Ui) {
    let Some(peek) = app.sync_progress.as_ref() else {
        return;
    };
    if !peek.open {
        return;
    }
    let in_wizard = app.music_view == crate::gui::MusicView::Wizard;
    let mut hide = false;
    let mut cancel_requested = false;
    let mut back_to_library = false;

    let p = app.sync_progress.as_mut().expect("checked above");
    ScrollArea::vertical()
        .id_source("sync_progress_panel")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width());
            egui::Frame::none()
                .fill(theme::RAIL_BG)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .rounding(egui::Rounding::same(12.0))
                .shadow(egui::epaint::Shadow::default())
                .inner_margin(egui::Margin::same(18.0))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
            let heading = if app.pending_playlist_push {
                "Sync done — sending playlists…"
            } else if p.result.is_some() {
                if p.failed { "Sync failed" } else { "Sync complete" }
            } else {
                p.title()
            };
            ui.label(
                RichText::new(heading).size(20.0).strong().color(theme::TEXT),
            );
            theme::meta(
                ui,
                &format!(
                    "{} · {}{}",
                    dir_phrase(p.dir),
                    p.source.display(),
                    if p.fixture { " · selected tracks only" } else { "" }
                ),
            );
            ui.add_space(10.0);

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(p.elapsed())
                        .monospace()
                        .size(28.0)
                        .strong()
                        .color(theme::TEXT),
                );
                if p.running() {
                    ui.spinner();
                    ui.label(
                        RichText::new("Working — keep the phone connected.")
                            .size(12.0)
                            .color(theme::TEXT_DIM),
                    );
                }
            });
            ui.add_space(6.0);
            if p.progress_total > 0 {
                let frac = (p.progress_current as f32 / p.progress_total as f32).clamp(0.0, 1.0);
                ui.add(
                    egui::ProgressBar::new(frac)
                        .desired_width(ui.available_width())
                        .fill(theme::ACCENT)
                );
                if !p.progress_label.is_empty() {
                    ui.label(
                        RichText::new(format!(
                            "{} · {}/{}",
                            p.progress_label, p.progress_current, p.progress_total
                        ))
                        .size(11.0)
                        .color(theme::TEXT_DIM),
                    );
                }
            } else {
                ui.add(
                    egui::ProgressBar::new(if p.running() { 0.0 } else { 1.0 })
                        .animate(p.running())
                        .desired_width(ui.available_width())
                        .fill(theme::ACCENT)
                );
                if !p.progress_label.is_empty() {
                    ui.label(
                        RichText::new(p.progress_label.as_str())
                            .size(11.0)
                            .color(theme::TEXT_DIM),
                    );
                }
            }
            ui.add_space(8.0);

            match (p.add, p.keep) {
                (Some(add), Some(keep)) => {
                    ui.label(
                        RichText::new(format!(
                            "≈{add} to add · {keep} already in sync · 0 to remove"
                        ))
                        .size(12.0)
                        .color(theme::TEXT_MUTED),
                    );
                }
                _ => {
                    ui.label(
                        RichText::new("Additive only — nothing is removed from either side.")
                            .size(12.0)
                            .color(theme::TEXT_MUTED),
                    );
                }
            }
            ui.add_space(6.0);

            ScrollArea::vertical()
                .id_source("sync_progress_log")
                .max_height((ui.available_height() * 0.5).clamp(160.0, 420.0))
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    log_lines(ui, &p.log, 200, p.running(), p.failed);
                });

            if let Some(result) = &p.result {
                ui.add_space(8.0);
                let color = if p.failed {
                    theme::ERR
                } else if p.not_implemented() {
                    theme::STAR
                } else {
                    theme::OK
                };
                ui.label(RichText::new(result.as_str()).size(12.5).color(color));
            }

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if p.running() {
                    if ui.button("Cancel sync").clicked() {
                        cancel_requested = true;
                    }
                    if ui.button("Hide window").clicked() {
                        hide = true;
                    }
                    theme::meta(ui, "Sync keeps running in the background.");
                } else {
                    let close = ui.add_sized(
                        [130.0, 32.0],
                        egui::Button::new(
                            RichText::new("Close").strong().color(Color32::WHITE),
                        )
                        .fill(theme::ACCENT)
                        .stroke(Stroke::new(1.0, theme::ACCENT_EDGE)),
                    );
                    if close.clicked() {
                        hide = true;
                    }
                    if in_wizard
                        && ui
                            .add_sized([170.0, 32.0], egui::Button::new("Back to library"))
                            .clicked()
                    {
                        back_to_library = true;
                        hide = true;
                    }
                }
            });
                });
        });

    if let Some(p) = app.sync_progress.as_mut() {
        p.open = !hide;
    }
    if cancel_requested {
        app.cancel_sync();
    }
    if back_to_library {
        app.music_view = crate::gui::MusicView::Library;
        app.wizard_step = 1;
    }
}

/// Small repaint helper: keep frames coming while a sync is running so the
/// elapsed clock and animated bar advance.
pub fn needs_repaint(app: &FilesApp) -> bool {
    is_running(app)
}

/// Per-line state in a sync log: earlier lines are done, the last
/// line is the current step while running (spinner), and the result
/// line of a failed run is marked failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLineState {
    Done,
    Current,
    Failed,
}

pub fn log_line_state(idx: usize, total: usize, running: bool, failed: bool) -> LogLineState {
    if !running && failed && total > 0 && idx + 1 == total {
        LogLineState::Failed
    } else if running && idx + 1 == total {
        LogLineState::Current
    } else {
        LogLineState::Done
    }
}

/// Shared log rendering for the wizard step (the window has its own scroll).
pub fn log_lines(ui: &mut Ui, lines: &[String], max: usize, running: bool, failed: bool) {
    let start = lines.len().saturating_sub(max);
    for (off, line) in lines[start..].iter().enumerate() {
        let state = log_line_state(start + off, lines.len(), running, failed);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            match state {
                LogLineState::Done => {
                    ui.label(RichText::new("✓").size(12.0).color(theme::OK));
                }
                LogLineState::Current => {
                    ui.spinner();
                }
                LogLineState::Failed => {
                    ui.label(RichText::new("✗").size(12.0).color(theme::ERR));
                }
            }
            ui.add(
                egui::Label::new(
                    RichText::new(line.as_str())
                        .monospace()
                        .size(12.0)
                        .color(theme::TEXT_FAINT),
                )
                .wrap(true),
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{LogLineState, log_line_state};

    #[test]
    fn log_line_states_track_progress() {
        // Running: all but last done, last current.
        assert_eq!(log_line_state(0, 3, true, false), LogLineState::Done);
        assert_eq!(log_line_state(1, 3, true, false), LogLineState::Done);
        assert_eq!(log_line_state(2, 3, true, false), LogLineState::Current);
        // Finished ok: everything done.
        assert_eq!(log_line_state(2, 3, false, false), LogLineState::Done);
        // Finished failed: only the result line is failed.
        assert_eq!(log_line_state(1, 3, false, true), LogLineState::Done);
        assert_eq!(log_line_state(2, 3, false, true), LogLineState::Failed);
        // Empty log: no current line.
        assert_eq!(log_line_state(0, 0, true, false), LogLineState::Done);
    }
}
