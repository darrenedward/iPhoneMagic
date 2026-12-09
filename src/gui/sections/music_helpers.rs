//! Pure formatting/sorting helpers for the Music section, split out to keep
//! `music.rs` under the 500-line cap.

use eframe::egui::{Align2, Color32, FontId, Pos2, Sense, Ui, Vec2};

use crate::catalog::TrackJson;

/// Sort key that pushes missing metadata to the end of an ascending sort
/// instead of letting `[unknown]` sort before artists beginning with "a".
pub fn sort_key(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("[unknown]") || t.eq_ignore_ascii_case("unknown") {
        "\u{10ffff}".to_string()
    } else {
        t.to_lowercase()
    }
}


/// Device rows often carry the literal tag `[unknown]`; show a dash instead.
pub fn display_name(s: &str) -> &str {
    let t = s.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("[unknown]") || t.eq_ignore_ascii_case("unknown") {
        "—"
    } else {
        t
    }
}


/// Fixed-width table cell, painted directly so text honours the column's
/// horizontal alignment instead of being centred by a widget's layout.
pub fn cell(ui: &mut Ui, width: f32, text: &str, font: FontId, color: Color32, right: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 20.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let (pos, align) = if right {
        (
            Pos2::new(rect.right() - 10.0, rect.center().y),
            Align2::RIGHT_CENTER,
        )
    } else {
        (
            Pos2::new(rect.left() + 10.0, rect.center().y),
            Align2::LEFT_CENTER,
        )
    };
    ui.painter().text(pos, align, text, font, color);
}


pub fn fmt_ms(ms: u32) -> String {
    let secs = ms as u64 / 1000;
    format!("{}:{:02}", secs / 60, secs % 60)
}


pub fn rating_stars(rating: u32) -> String {
    let n = (rating / 20).min(5);
    "★".repeat(n as usize) + &"☆".repeat((5 - n) as usize)
}


/// Small helper reused by the inspector to render a track headline.
pub fn track_headline(t: &TrackJson) -> String {
    format!("{} — {}", t.artist, t.title)
}
