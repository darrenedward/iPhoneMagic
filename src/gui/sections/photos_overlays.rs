//! # Photo overlays
//!
//! Full-screen photo viewer and the in-page operation progress
//! card shared by the Photos section views.

use eframe::egui::{
    self, Align, Align2, Color32, FontId, Layout, Pos2, Rect, RichText, Rounding, Sense,
    Stroke, Ui, Vec2,
};

use crate::gui::theme;
use crate::gui::worker::Cmd;
use crate::gui::FilesApp;

use super::photos::is_video;

/// Expanded single-photo view: full-resolution original when it
/// decoded (JPEG/PNG), else iOS's cached JPEG preview letterboxed.
pub(crate) fn viewer_ui(app: &mut FilesApp, ui: &mut Ui) {
    let Some(path) = app.photo_viewer.clone() else {
        return;
    };
    let (name, size_bytes, video) = app
        .photos
        .iter()
        .find(|e| e.full_path == path)
        .map(|e| (e.name.clone(), e.file_size, is_video(&e.name)))
        .unwrap_or_else(|| (path.clone(), None, false));

    ui.horizontal(|ui| {
        if ui.button("← All photos").clicked() {
            stop_video(app);
            app.photo_viewer = None;
        }
        ui.add_space(8.0);
        ui.label(
            RichText::new(&name)
                .size(14.0)
                .strong()
                .color(theme::TEXT_BODY),
        );
        if let Some(n) = size_bytes {
            ui.label(
                RichText::new(theme::fmt_bytes(n))
                    .size(11.0)
                    .color(theme::TEXT_DIM),
            );
        }
    });
    ui.add_space(10.0);

    let full = app.photo_full.get(&path).cloned();
    let tex = (if video && session_is(app, &name) {
        app.video_tex.clone()
    } else {
        None
    })
    .or_else(|| full.clone())
    .or_else(|| app.photo_thumbs.get(&path).cloned());
    match tex {
        Some(tex) => {
            // Reserve room for the controls/meta row below the image,
            // otherwise it is pushed off the bottom of the window.
            let reserve = if video { 76.0 } else { 28.0 };
            let avail = Vec2::new(
                ui.available_size().x,
                (ui.available_size().y - reserve).max(50.0),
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
            if full.is_none() && !video {
                theme::meta(
                    ui,
                    "Device preview — the original is HEIC; use Pull to computer in the inspector for the full file.",
                );
            }
            if video {
                video_row(app, ui, &path, &name);
            }
        }
        None => {
            // Queue whichever previews we do not have yet.
            if !app.photo_thumbs_requested.contains(&path) {
                app.photo_thumbs_requested.insert(path.clone());
                app.send_cmd(Cmd::PhotoThumb {
                    photo_path: path.clone(),
                });
            }
            if !video && !app.photo_full_requested.contains(&path) {
                app.photo_full_requested.insert(path.clone());
                app.send_cmd(Cmd::PhotoFull {
                    photo_path: path.clone(),
                });
            }
            if video {
                video_row(app, ui, &path, &name);
            }
            ui.horizontal(|ui| {
                ui.spinner();
                theme::meta(ui, "Loading photo…");
            });
        }
    }
}

pub(crate) fn stem_lower(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, _)) => stem.to_lowercase(),
        None => name.to_lowercase(),
    }
}

/// Small "LIVE" pill for stills that carry a paired .MOV.
pub(crate) fn live_badge(ui: &Ui, rect: Rect) {
    let r = Rect::from_min_size(
        Pos2::new(rect.left() + 5.0, rect.bottom() - 18.0),
        Vec2::new(32.0, 13.0),
    );
    ui.painter()
        .rect_filled(r, Rounding::same(3.0), Color32::from_black_alpha(170));
    ui.painter().text(
        r.center(),
        Align2::CENTER_CENTER,
        "LIVE",
        FontId::proportional(9.0),
        Color32::WHITE,
    );
}


/// In-page progress card for photo operations (push / album
/// changes / album loading): title, elapsed clock, recent log
/// lines and the final result. Dismissible once finished.
pub(crate) fn photo_progress_panel(app: &mut FilesApp, ui: &mut Ui) {
    if !app.photo_op_busy && app.photo_op_done.is_none() {
        return;
    }
    // Finished results linger briefly (8s) then disappear on
    // their own; the panel only comes back when a new op starts
    // (plug-in load, Rescan, push, album change).
    if !app.photo_op_busy {
        let expired = app
            .photo_op_done_at
            .map(|t| t.elapsed() >= std::time::Duration::from_secs(8))
            .unwrap_or(false);
        if expired {
            app.photo_op_log.clear();
            app.photo_op_done = None;
            app.photo_op_done_at = None;
            app.photo_op_title.clear();
            return;
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(500));
    }
    let done_text = app.photo_op_done.clone();
    let mut dismiss = false;
    egui::Frame::none()
        .fill(theme::RAIL_BG)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .rounding(Rounding::same(10.0))
        .inner_margin(egui::Margin::same(12.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if app.photo_op_busy {
                    ui.spinner();
                    ui.label(
                        RichText::new(&app.photo_op_title)
                            .size(13.0)
                            .strong()
                            .color(theme::TEXT),
                    );
                    if let Some(t) = app.photo_op_started {
                        let secs = t.elapsed().as_secs();
                        theme::meta(ui, &format!("{:02}:{:02}", secs / 60, secs % 60));
                    }
                } else if let Some(done) = &app.photo_op_done {
                    // Finished: the result replaces the stale
                    // operation title as the heading.
                    let color = if done.contains("failed") {
                        theme::ERR
                    } else {
                        theme::OK
                    };
                    ui.label(
                        RichText::new(done.as_str())
                            .size(13.0)
                            .strong()
                            .color(color),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !app.photo_op_busy && ui.button("×").clicked() {
                        dismiss = true;
                    }
                });
            });
            for line in app.photo_op_log.iter().rev().take(6).collect::<Vec<_>>().iter().rev() {
                // The finishing message is already the heading.
                if done_text.as_deref() == Some(line.as_str()) {
                    continue;
                }
                ui.label(
                    RichText::new(line.as_str())
                        .size(11.0)
                        .monospace()
                        .color(theme::TEXT_FAINT),
                );
            }
        });
    if dismiss {
        app.photo_op_log.clear();
        app.photo_op_done = None;
        app.photo_op_done_at = None;
        app.photo_op_title.clear();
    }
    ui.add_space(10.0);
}

pub(crate) fn ffmpeg_cmd(setting: &str) -> String {
    if setting.is_empty() {
        "ffmpeg".to_string()
    } else {
        setting.to_string()
    }
}

/// First-frame JPEG extraction via ffmpeg (HEIC stills + video
/// posters). Returns JPEG bytes on success.
pub(crate) fn ffmpeg_jpeg(ffmpeg: &str, path: &std::path::Path) -> Option<Vec<u8>> {
    let out = std::process::Command::new(ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-frames:v", "1", "-f", "mjpeg", "pipe:1"])
        .output()
        .ok()?;
    if out.status.success() && !out.stdout.is_empty() {
        Some(out.stdout)
    } else {
        None
    }
}

/// rodio source over the shared PCM buffer: plays silence while
/// the decoder catches up, keeping the device clock (and thus A/V
/// sync) running. The sink is dropped externally to end playback.
struct PcmSource {
    buf: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<i16>>>,
}

impl Iterator for PcmSource {
    type Item = i16;
    fn next(&mut self) -> Option<i16> {
        Some(self.buf.lock().unwrap().pop_front().unwrap_or(0))
    }
}

impl rodio::Source for PcmSource {
    fn channels(&self) -> u16 {
        crate::gui::worker::AUDIO_CHANNELS
    }
    fn sample_rate(&self) -> u32 {
        crate::gui::worker::AUDIO_RATE
    }
    fn current_frame_len(&self) -> Option<usize> {
        None
    }
    fn total_duration(&self) -> Option<std::time::Duration> {
        None
    }
}

/// Lazily create the rodio output stream + sink for embedded audio.
pub(crate) fn ensure_video_audio_sink(app: &mut FilesApp) {
    if app.video_audio_sink.is_some() {
        return;
    }
    if app.video_audio_stream.is_none() {
        match rodio::OutputStream::try_default() {
            Ok(pair) => app.video_audio_stream = Some(pair),
            Err(e) => {
                app.status = format!("no audio output: {e}");
                return;
            }
        }
    }
    let sink = {
        let (_stream, handle) = app.video_audio_stream.as_ref().unwrap();
        rodio::Sink::try_new(handle)
    };
    match sink {
        Ok(sink) => {
            sink.set_volume(app.media_volume);
            sink.append(PcmSource {
                buf: app.video_audio_buf.clone(),
            });
            app.video_audio_sink = Some(sink);
        }
        Err(e) => {
            app.status = format!("audio sink: {e}");
        }
    }
}

/// Stop embedded playback (if any) and clear its state.
pub(crate) fn stop_video(app: &mut FilesApp) {
    if app.video_source.is_some() {
        app.send_cmd(Cmd::VideoStop);
        app.video_source = None;
        app.video_tex = None;
        app.video_w = 0;
        app.video_h = 0;
        app.video_playing = false;
        app.video_ended = false;
        app.video_audio_sink = None;
        // Drop the stream too, or Plasma keeps its speaker badge.
        app.video_audio_stream = None;
        app.video_audio_done = false;
        app.video_audio_buf.lock().unwrap().clear();
        app.video_pos = 0.0;
        app.video_duration = 0.0;
        app.video_fps = 0.0;
    }
}

/// True when the running embedded session belongs to the file with
/// this bare name (phone-cache and local files both key by name).
/// Viewers use this so a stale session from another video can never
/// hijack the texture/controls of the video being viewed.
pub(crate) fn session_is(app: &FilesApp, name: &str) -> bool {
    app.video_source
        .as_ref()
        .map(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy() == name)
                .unwrap_or(false)
        })
        .unwrap_or(false)
}

/// Begin embedded playback of a local file in the viewer.
pub(crate) fn start_embedded(app: &mut FilesApp, local_path: std::path::PathBuf) {
    app.video_source = Some(local_path.clone());
    app.video_tex = None;
    app.video_w = 0;
    app.video_h = 0;
    app.video_playing = true;
    app.video_ended = false;
    app.video_audio_sink = None;
    app.video_audio_done = false;
    app.video_audio_buf.lock().unwrap().clear();
    app.video_pos = 0.0;
    app.video_duration = 0.0;
    app.video_fps = 0.0;
    app.send_cmd(Cmd::VideoPlay {
        local_path,
        ffmpeg: ffmpeg_cmd(&app.settings.ffmpeg_path),
    });
}

fn fmt_time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Play/pause + seek controls for an active embedded session.
pub(crate) fn video_controls(app: &mut FilesApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        let label = if app.video_playing {
            "⏸ Pause"
        } else if app.video_ended {
            "↺ Replay"
        } else {
            "▶ Play"
        };
        if ui.button(label).clicked() {
            if app.video_playing {
                app.send_cmd(Cmd::VideoPause);
                app.video_playing = false;
                if let Some(s) = &app.video_audio_sink {
                    s.pause();
                }
            } else if app.video_ended {
                // Session reader is gone; restart decode from 0.
                if let Some(src) = app.video_source.clone() {
                    start_embedded(app, src);
                }
            } else {
                app.send_cmd(Cmd::VideoResume);
                app.video_playing = true;
                if let Some(s) = &app.video_audio_sink {
                    s.play();
                }
            }
        }
        // Length line (pink, mirrors the music bar): drag to seek.
        let seek_w = (ui.available_width() - 300.0).max(80.0);
        let (rect, resp) =
            ui.allocate_exact_size(Vec2::new(seek_w, 26.0), Sense::click_and_drag());
        let frac = if app.video_duration > 0.0 {
            if resp.dragged() {
                match ui.input(|i| i.pointer.interact_pos()) {
                    Some(p) => ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0),
                    None => (app.video_pos / app.video_duration) as f32,
                }
            } else {
                (app.video_pos / app.video_duration) as f32
            }
        } else {
            0.0
        };
        crate::gui::music_player::pink_line(ui, rect, frac, true);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.drag_released() && app.video_duration > 0.0 {
            if let Some(p) = ui.input(|i| i.pointer.interact_pos()) {
                let f = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64;
                let target = app.video_duration * f;
                app.video_pos = target;
                app.video_playing = true;
                app.video_ended = false;
                app.send_cmd(Cmd::VideoSeek { seconds: target });
            }
        }
        theme::meta(
            ui,
            &format!("{} / {}", fmt_time(app.video_pos), fmt_time(app.video_duration)),
        );
        // Volume line (shared media volume): speaker + pink slider + %.
        let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
        crate::gui::icons::paint(
            ui.painter(),
            icon_rect,
            crate::gui::icons::Icon::Volume,
            if app.media_volume > 0.0 {
                theme::ACCENT_HI
            } else {
                theme::TEXT_FAINT
            },
        );
        if let Some(v) = crate::gui::music_player::volume_slider(ui, app.media_volume) {
            app.set_media_volume(v);
        }
        ui.label(
            RichText::new(format!("{}%", (app.media_volume * 100.0).round() as i64))
                .monospace()
                .size(11.0)
                .color(theme::TEXT_DIM),
        );
    });
}

/// Phone-video row under the viewer image: embedded controls
/// while a session runs, otherwise the download-and-play button.
fn video_row(app: &mut FilesApp, ui: &mut Ui, path: &str, name: &str) {
    if session_is(app, name) {
        video_controls(app, ui);
    } else {
        // Stale session from another video: stop it so this viewer's
        // Play starts the right file (the old "only the first video
        // plays" bug).
        if app.video_source.is_some() {
            stop_video(app);
        }
        play_button(app, ui, path, name);
    }
}

/// Play button for phone videos: plays embedded from the local
/// cache when already downloaded, otherwise downloads (streamed)
/// first — PhotoPlayReady then starts embedded playback.
fn play_button(app: &mut FilesApp, ui: &mut Ui, path: &str, name: &str) {
    let state = crate::gui::settings::effective_state_dir(&app.settings);
    let cache = state.join("photos-work").join("video-cache").join(name);
    if cache.exists() {
        if ui.button("▶ Play video").clicked() {
            start_embedded(app, cache);
        }
    } else if ui.button("▶ Download & play video").clicked() {
        app.photo_pending_play = Some(path.to_string());
        app.send_cmd(Cmd::PhotoPlay {
            state,
            photo_path: path.to_string(),
        });
        app.status = format!("downloading {name} for playback…");
    }
    theme::meta(ui, "Plays embedded below — downloads to a local cache first.");
}
