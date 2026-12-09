//! # Native local music player
//!
//! `egui` has no audio output, so local playback uses the native `rodio`
//! crate. Local files only; no cloud. Mirrors the *idea* of iPhoneMagic's
//! webview `<audio>` player (play/pause, prev/next, seek-ish, volume, current
//! track) in native Rust. NOT verified for actual sound output in this
//! environment; build-checked only.
//!
//! NOTE: phone-track preview would reuse `Cmd::Export` to a temp file then
//! `play_path`; not wired here.

use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink, Source};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const AUDIO_EXTS: [&str; 7] = ["mp3", "m4a", "aac", "wav", "flac", "ogg", "aiff"];

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| AUDIO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Recursively collect local audio files (deterministic order).
pub fn scan_dir(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(root) else { return; };
    let mut entries: Vec<_> = read.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            scan_dir(&p, out);
        } else if is_audio(&p) {
            out.push(p);
        }
    }
}

/// Decode-discard wrapper: skips `to_skip` samples before yielding
/// audio (rodio 0.17's Decoder has no seek_to; symphonia decodes far
/// faster than realtime so this is a sub-second stall on seek).
struct SkipTo {
    inner: Decoder<BufReader<std::fs::File>>,
    to_skip: usize,
}

impl Iterator for SkipTo {
    type Item = i16;
    fn next(&mut self) -> Option<i16> {
        while self.to_skip > 0 {
            self.inner.next()?;
            self.to_skip -= 1;
        }
        self.inner.next()
    }
}

impl Source for SkipTo {
    fn channels(&self) -> u16 {
        self.inner.channels()
    }
    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }
    fn current_frame_len(&self) -> Option<usize> {
        self.inner.current_frame_len()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
}

pub struct LocalPlayer {
    /// Opened lazily on first play, dropped on stop/end. Holding a
    /// stream registers a live PipeWire output, which makes KDE
    /// Plasma show a speaker badge on the taskbar even in silence.
    _stream: Option<OutputStream>,
    handle: Option<OutputStreamHandle>,
    sink: Option<Sink>,
    /// rodio's `stop()` is terminal for a sink (it can never play again),
    /// so each track gets a fresh sink and this tracks the Stop button.
    stopped: bool,
    pub playlist: Vec<PathBuf>,
    pub index: usize,
    pub current: Option<PathBuf>,
    pub volume: f32,
    /// Total duration of the current track, if the decoder knows it.
    pub duration: Option<Duration>,
    /// Playback position when last started/resumed (wall-clock base).
    pos_base: Duration,
    /// When the current playing stretch started (None = paused/stopped).
    playing_since: Option<Instant>,
}

impl LocalPlayer {
    /// Create a player with no output opened yet; the device is
    /// opened lazily on first play (see `ensure_output`), so merely
    /// starting the app never registers an audio stream.
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            _stream: None,
            handle: None,
            sink: None,
            stopped: false,
            playlist: Vec::new(),
            index: 0,
            current: None,
            volume: 1.0,
            duration: None,
            pos_base: Duration::ZERO,
            playing_since: None,
        })
    }

    /// Open the default output device if not already open.
    fn ensure_output(&mut self) -> bool {
        if self.handle.is_some() {
            return true;
        }
        match OutputStream::try_default() {
            Ok((stream, handle)) => {
                self._stream = Some(stream);
                self.handle = Some(handle);
                true
            }
            Err(_) => false,
        }
    }

    /// Drop sink/handle/stream, deregistering the audio output.
    fn close_output(&mut self) {
        self.sink = None;
        self.handle = None;
        self._stream = None;
    }

    /// A track that played to completion leaves an empty, unpaused
    /// sink whose stream keeps the device (and Plasma's speaker
    /// badge) alive in silence. Release it like a stop.
    pub fn release_if_ended(&mut self) {
        let ended = self.current.is_some()
            && !self.stopped
            && matches!(&self.sink, Some(s) if s.empty() && !s.is_paused());
        if ended {
            self.stop();
        }
    }

    /// Build a playlist from a local directory and start at `index`.
    pub fn load_dir(&mut self, root: &Path, index: usize) -> bool {
        let mut files = Vec::new();
        scan_dir(root, &mut files);
        self.load_files(files, index)
    }

    /// Play an explicit file queue starting at `index` (table/playlist).
    pub fn load_files(&mut self, files: Vec<PathBuf>, index: usize) -> bool {
        self.playlist = files;
        self.index = index.min(self.playlist.len().saturating_sub(1));
        self.play_current()
    }

    /// Play the current track, auto-skipping undecodable files.
    pub fn play_current(&mut self) -> bool {
        if self.playlist.is_empty() {
            return false;
        }
        for _ in 0..self.playlist.len() {
            let Some(path) = self.playlist.get(self.index).cloned() else {
                return false;
            };
            if self.play_path(&path) {
                return true;
            }
            self.index = (self.index + 1) % self.playlist.len();
        }
        false
    }

    pub fn play_path(&mut self, path: &Path) -> bool {
        self.play_at(path, Duration::ZERO, false)
    }

    /// Start `path` at `offset` (decode-discard), paused if asked.
    /// Fresh sink per start: a stopped rodio sink can never play
    /// again, and dropping the old sink stops the previous track.
    fn play_at(&mut self, path: &Path, offset: Duration, start_paused: bool) -> bool {
        let Ok(file) = std::fs::File::open(path) else {
            return false;
        };
        let Ok(source) = Decoder::new(BufReader::new(file)) else {
            return false;
        };
        let duration = source.total_duration().or_else(|| {
            // Many MP3s carry no duration header the decoder can use;
            // lofty computes one from the file properties.
            use lofty::prelude::*;
            lofty::read_from_path(path).ok().and_then(|t| {
                let d = t.properties().duration();
                if d.is_zero() { None } else { Some(d) }
            })
        });
        let skip = if offset > Duration::ZERO {
            (offset.as_secs_f64() * source.sample_rate() as f64 * source.channels() as f64)
                as usize
        } else {
            0
        };
        if !self.ensure_output() {
            return false;
        }
        let Ok(sink) = Sink::try_new(self.handle.as_ref().unwrap()) else {
            return false;
        };
        sink.set_volume(self.volume);
        if skip > 0 {
            sink.append(SkipTo {
                inner: source,
                to_skip: skip,
            });
        } else {
            sink.append(source);
        }
        self.sink = Some(sink);
        self.duration = duration;
        self.pos_base = offset;
        self.stopped = false;
        self.current = Some(path.to_path_buf());
        if start_paused {
            if let Some(s) = &self.sink {
                s.pause();
            }
            self.playing_since = None;
        } else {
            if let Some(s) = &self.sink {
                s.play();
            }
            self.playing_since = Some(Instant::now());
        }
        true
    }

    /// Wall-clock position estimate (rodio 0.17 exposes no sink
    /// position): base offset + elapsed while playing, clamped.
    pub fn position(&self) -> Duration {
        let pos = match self.playing_since {
            Some(t) => self.pos_base + t.elapsed(),
            None => self.pos_base,
        };
        match self.duration {
            Some(d) => pos.min(d),
            None => pos,
        }
    }

    /// Seek by rebuilding the decoder at the offset (decode-discard).
    pub fn seek_to(&mut self, target: Duration) -> bool {
        let Some(path) = self.current.clone() else {
            return false;
        };
        let start_paused = self.stopped || self.is_paused();
        let target = match self.duration {
            Some(d) => target.min(d),
            None => target,
        };
        self.play_at(&path, target, start_paused)
    }

    pub fn is_playing(&self) -> bool {
        self.current.is_some()
            && !self.stopped
            && matches!(&self.sink, Some(s) if !s.is_paused() && !s.empty())
    }

    pub fn is_paused(&self) -> bool {
        self.sink.as_ref().map(|s| s.is_paused()).unwrap_or(true)
    }

    pub fn is_empty(&self) -> bool {
        self.sink.as_ref().map(|s| s.empty()).unwrap_or(true)
    }

    pub fn toggle_pause(&mut self) {
        if self.stopped || self.sink.is_none() {
            // Stopped sinks can't resume; restart the current track.
            self.play_current();
        } else if self.is_paused() {
            if let Some(s) = &self.sink {
                s.play();
            }
            self.playing_since = Some(Instant::now());
        } else {
            if let Some(t) = self.playing_since.take() {
                self.pos_base += t.elapsed();
            }
            if let Some(s) = &self.sink {
                s.pause();
            }
        }
    }

    pub fn stop(&mut self) {
        if let Some(s) = &self.sink {
            s.stop();
        }
        self.close_output();
        self.stopped = true;
        self.playing_since = None;
        self.pos_base = Duration::ZERO;
    }

    pub fn set_volume(&mut self, v: f32) {
        self.volume = v.clamp(0.0, 1.0);
        if let Some(s) = &self.sink {
            s.set_volume(self.volume);
        }
    }

    pub fn next(&mut self) -> bool {
        if self.playlist.is_empty() {
            return false;
        }
        self.index = (self.index + 1) % self.playlist.len();
        self.play_current()
    }

    pub fn prev(&mut self) -> bool {
        if self.playlist.is_empty() {
            return false;
        }
        self.index = if self.index == 0 { self.playlist.len() - 1 } else { self.index - 1 };
        self.play_current()
    }
}

/// Themed player bar: same pill icon-buttons as the rest of the GUI.
/// Pink progress/volume line: outlined track, accent fill, white
/// handle. With `ticks`, quartile ticks + % labels (length lines).
pub(crate) fn pink_line(ui: &eframe::egui::Ui, rect: eframe::egui::Rect, frac: f32, ticks: bool) {
    use eframe::egui::{FontId, Pos2, Rect, Rounding, Stroke};
    if !ui.is_rect_visible(rect) {
        return;
    }
    let frac = frac.clamp(0.0, 1.0);
    let cy = if ticks {
        rect.top() + 7.0
    } else {
        rect.center().y
    };
    let track = Rect::from_min_max(
        Pos2::new(rect.left(), cy - 2.0),
        Pos2::new(rect.right(), cy + 2.0),
    );
    ui.painter()
        .rect_filled(track, Rounding::same(2.0), crate::gui::theme::PILL_BORDER);
    let filled_x = rect.left() + rect.width() * frac;
    let filled = Rect::from_min_max(
        Pos2::new(rect.left(), cy - 2.0),
        Pos2::new(filled_x, cy + 2.0),
    );
    ui.painter()
        .rect_filled(filled, Rounding::same(2.0), crate::gui::theme::ACCENT);
    if ticks {
        // Quartile ticks with % labels under the track.
        for q in [0.25f32, 0.5, 0.75] {
            let x = rect.left() + rect.width() * q;
            ui.painter().line_segment(
                [Pos2::new(x, cy - 4.0), Pos2::new(x, cy + 4.0)],
                Stroke::new(1.0, crate::gui::theme::TEXT),
            );
            ui.painter().text(
                Pos2::new(x, rect.bottom() - 1.0),
                eframe::egui::Align2::CENTER_BOTTOM,
                format!("{}%", (q * 100.0) as i64),
                FontId::proportional(8.0),
                crate::gui::theme::TEXT_FAINT,
            );
        }
    }
    ui.painter()
        .circle_filled(Pos2::new(filled_x, cy), 6.0, crate::gui::theme::TEXT);
    ui.painter().circle_stroke(
        Pos2::new(filled_x, cy),
        6.0,
        Stroke::new(1.0, crate::gui::theme::BORDER),
    );
}

/// Shared pink volume slider (music bar + video controls).
/// Returns the new volume while dragged/clicked.
pub(crate) fn volume_slider(ui: &mut eframe::egui::Ui, value: f32) -> Option<f32> {
    use eframe::egui::{Sense, Vec2};
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(120.0, 20.0), Sense::click_and_drag());
    pink_line(ui, rect, value, false);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(eframe::egui::CursorIcon::PointingHand);
    }
    if resp.dragged() || resp.clicked() {
        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
            return Some(((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0));
        }
    }
    None
}

fn fmt_dur(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

pub fn player_bar(app: &mut super::FilesApp, ui: &mut eframe::egui::Ui) {
    use crate::gui::icons::{self, Icon};
    use crate::gui::theme;
    use eframe::egui;

    let Some(player) = app.player.as_mut() else {
        ui.label(
            egui::RichText::new("no audio output available")
                .size(12.0)
                .color(theme::TEXT_DIM),
        );
        return;
    };
    // Track ended in silence: drop the output stream so the desktop
    // taskbar's speaker badge vanishes too.
    player.release_if_ended();
    let mut pending_vol: Option<f32> = None;
    ui.vertical(|ui| {
    ui.horizontal(|ui| {
        if icons::icon_button(ui, Icon::Prev, "Prev").clicked() && !player.prev() {
            app.status = "couldn't play that track (unsupported format?)".into();
        }
        let playing = player.is_playing();
        let (icon, label) = if playing {
            (Icon::Pause, "Pause")
        } else {
            (Icon::Play, "Play")
        };
        if icons::icon_button(ui, icon, label).clicked() {
            player.toggle_pause();
        }
        if icons::icon_button(ui, Icon::Next, "Next").clicked() && !player.next() {
            app.status = "couldn't play that track (unsupported format?)".into();
        }
        if icons::icon_button(ui, Icon::Stop, "Stop").clicked() {
            player.stop();
        }
        let title = player
            .current
            .as_ref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or("nothing playing")
            .to_string();
        ui.add_space(6.0);
        // Volume group only appears while a track is loaded and not
        // stopped/ended (paused keeps it — volume is adjustable before
        // resuming). With nothing loaded the bar is just transport.
        let show_volume = player.current.is_some() && !player.stopped && !player.is_empty();
        // Title gets its own reserved slot (clipped) so it can never run
        // under the right-aligned volume group.
        let reserve = if show_volume { 215.0 } else { 0.0 };
        let title_w = (ui.available_width() - reserve).max(140.0);
        let (title_rect, _) =
            ui.allocate_exact_size(egui::Vec2::new(title_w, 20.0), egui::Sense::hover());
        if ui.is_rect_visible(title_rect) {
            let painter = ui.painter().with_clip_rect(title_rect);
            painter.text(
                title_rect.left_center(),
                egui::Align2::LEFT_CENTER,
                theme::clip(&title, 48),
                egui::FontId::proportional(12.0),
                theme::TEXT_BODY,
            );
        }
        if show_volume {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Percentage readout (rightmost) — shared media volume.
                ui.label(
                    egui::RichText::new(format!("{}%", (app.media_volume * 100.0).round() as i64))
                        .monospace()
                        .size(11.0)
                        .color(theme::TEXT_DIM),
                );
                if let Some(v) = volume_slider(ui, app.media_volume) {
                    pending_vol = Some(v);
                }
                // Speaker glyph (left of the track)
                let (icon_rect, _) = ui.allocate_exact_size(egui::Vec2::splat(18.0), egui::Sense::hover());
                icons::paint(
                    ui.painter(),
                    icon_rect,
                    Icon::Volume,
                    if app.media_volume > 0.0 {
                        theme::ACCENT_HI
                    } else {
                        theme::TEXT_FAINT
                    },
                );
            });
        }
    });
        // Length line: elapsed / total + seek (shared pink-line style,
        // quartile ticks).
        if let Some(dur) = player.duration {
            if dur > Duration::ZERO {
                ui.horizontal(|ui| {
                    let pos = player.position();
                    ui.label(
                        egui::RichText::new(fmt_dur(pos))
                            .monospace()
                            .size(11.0)
                            .color(theme::TEXT_DIM),
                    );
                    let seek_w = (ui.available_width() - 112.0).max(80.0);
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::Vec2::new(seek_w, 26.0),
                        egui::Sense::click_and_drag(),
                    );
                    let frac = if resp.dragged() {
                        match ui.input(|i| i.pointer.interact_pos()) {
                            Some(p) => ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0),
                            None => (pos.as_secs_f64() / dur.as_secs_f64()) as f32,
                        }
                    } else {
                        (pos.as_secs_f64() / dur.as_secs_f64()) as f32
                    };
                    pink_line(ui, rect, frac, true);
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if resp.drag_released() {
                        if let Some(p) = ui.input(|i| i.pointer.interact_pos()) {
                            let f = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                            if !player.seek_to(dur.mul_f64(f as f64)) {
                                app.status = "couldn't seek there".into();
                            }
                        }
                    }
                    ui.label(
                        egui::RichText::new(fmt_dur(dur))
                            .monospace()
                            .size(11.0)
                            .color(theme::TEXT_DIM),
                    );
                });
            }
        }
    });
    if let Some(v) = pending_vol {
        app.set_media_volume(v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_player_opens_no_output() {
        // Startup must not register a PipeWire stream (Plasma speaker
        // badge); the device opens only on first play.
        let p = LocalPlayer::new().unwrap();
        assert!(p.handle.is_none() && p.sink.is_none() && p._stream.is_none());
        assert!(p.is_empty() && !p.is_playing());
    }

    #[test]
    fn stop_and_release_if_ended_are_idempotent_without_output() {
        let mut p = LocalPlayer::new().unwrap();
        p.release_if_ended();
        p.stop();
        p.release_if_ended();
        assert!(p.sink.is_none() && p.handle.is_none());
        assert!(!p.play_current());
        assert!(p.handle.is_none());
    }
}
