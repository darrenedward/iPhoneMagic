//! # GUI theme
//!
//! Palette and small drawing helpers lifted from the approved prototype
//! (`prototype-ui/variants.js`, variant A). egui has no CSS, so the few
//! effects the prototype relied on (vertical gradients, soft glow) are
//! re-created with plain painter calls.

use eframe::egui::{
    self, Color32, FontId, Rect, Rounding, Stroke, TextStyle, Ui, Vec2,
};

// ---------------------------------------------------------------------------
// Palette — keep in sync with VARIANT_A_CSS
// ---------------------------------------------------------------------------

pub const BG: Color32 = Color32::from_rgb(0x0a, 0x0a, 0x0c);
pub const RAIL_BG: Color32 = Color32::from_rgb(0x12, 0x12, 0x16);
pub const BORDER: Color32 = Color32::from_rgb(0x1e, 0x20, 0x26);
pub const PILL_BG: Color32 = Color32::from_rgb(0x17, 0x1a, 0x20);
pub const PILL_BORDER: Color32 = Color32::from_rgb(0x27, 0x2c, 0x35);
pub const PILL_HOVER: Color32 = Color32::from_rgb(0x1e, 0x22, 0x29);
pub const PILL_BORDER_HOVER: Color32 = Color32::from_rgb(0x3a, 0x41, 0x50);

pub const TEXT: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
pub const TEXT_BODY: Color32 = Color32::from_rgb(0xc6, 0xca, 0xd2);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0xaa, 0xb3, 0xc0);
pub const TEXT_DIM: Color32 = Color32::from_rgb(0x8b, 0x93, 0xa1);
pub const TEXT_FAINT: Color32 = Color32::from_rgb(0x6b, 0x72, 0x80);

pub const ACCENT: Color32 = Color32::from_rgb(0xe6, 0x2c, 0x52);
pub const ACCENT_HI: Color32 = Color32::from_rgb(0xff, 0x43, 0x68);
pub const ACCENT_EDGE: Color32 = Color32::from_rgb(0xff, 0x5a, 0x79);

pub const FIELD_BG: Color32 = Color32::from_rgb(0x17, 0x18, 0x1d);
pub const FIELD_BORDER: Color32 = Color32::from_rgb(0x2b, 0x2e, 0x35);

pub const STAR: Color32 = Color32::from_rgb(0xf6, 0xad, 0x55);
pub const BLUE: Color32 = Color32::from_rgb(0x5a, 0xc8, 0xfa);
pub const OK: Color32 = Color32::from_rgb(0x3c, 0xc8, 0x3c);
pub const ERR: Color32 = Color32::from_rgb(0xc8, 0x50, 0x50);

/// Row background on hover (prototype `#16181d`).
pub const ROW_HOVER: Color32 = Color32::from_rgb(0x16, 0x17, 0x1d);

// ---------------------------------------------------------------------------
// Style installation
// ---------------------------------------------------------------------------

/// Apply the dark palette + type scale once, at app creation.
pub fn install(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();

    style.text_styles = [
        (TextStyle::Heading, FontId::proportional(28.0)),
        (TextStyle::Body, FontId::proportional(13.0)),
        (TextStyle::Button, FontId::proportional(13.0)),
        (TextStyle::Small, FontId::proportional(11.0)),
        (TextStyle::Monospace, FontId::monospace(12.0)),
    ]
    .into();
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(10.0, 5.0);

    let v = &mut style.visuals;
    v.dark_mode = true;
    v.panel_fill = BG;
    v.window_fill = RAIL_BG;
    v.extreme_bg_color = FIELD_BG;
    v.faint_bg_color = Color32::from_rgb(0x14, 0x15, 0x1a);
    v.override_text_color = Some(TEXT_BODY);
    v.selection.bg_fill = ACCENT.gamma_multiply(0.45);
    v.selection.stroke = Stroke::new(1.0, ACCENT_HI);

    v.widgets.noninteractive.bg_fill = RAIL_BG;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_BODY);

    v.widgets.inactive.bg_fill = PILL_BG;
    v.widgets.inactive.weak_bg_fill = PILL_BG;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, PILL_BORDER);
    v.widgets.inactive.rounding = Rounding::same(6.0);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_BODY);

    v.widgets.hovered.bg_fill = PILL_HOVER;
    v.widgets.hovered.weak_bg_fill = PILL_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, PILL_BORDER_HOVER);
    v.widgets.hovered.rounding = Rounding::same(6.0);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);

    v.widgets.active.bg_fill = ACCENT.gamma_multiply(0.65);
    v.widgets.active.weak_bg_fill = ACCENT.gamma_multiply(0.65);
    v.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_EDGE);
    v.widgets.active.rounding = Rounding::same(6.0);
    v.widgets.active.fg_stroke = Stroke::new(1.0, TEXT);

    let active = v.widgets.active.clone();
    v.widgets.open = active;

    ctx.set_style(style);
}

// ---------------------------------------------------------------------------
// Text helpers
// ---------------------------------------------------------------------------

pub fn h1(ui: &mut Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .size(28.0)
            .strong()
            .color(TEXT),
    );
}

/// Uppercase category label (`LIBRARY`, `DEVICE`, …).
pub fn section_label(ui: &mut Ui, text: &str) {
    ui.label(
        egui::RichText::new(text.to_uppercase())
            .size(11.0)
            .strong()
            .color(TEXT_FAINT),
    );
}

/// Small muted body text.
pub fn meta(ui: &mut Ui, text: &str) {
    ui.add(
        egui::Label::new(egui::RichText::new(text).size(12.0).color(TEXT_DIM))
            .wrap(true),
    );
}

pub fn clip(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

pub fn fmt_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= KB * KB * KB {
        format!("{:.1} GB", b / (KB * KB * KB))
    } else if b >= KB * KB {
        format!("{:.1} MB", b / (KB * KB))
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

// ---------------------------------------------------------------------------
// Painting helpers
// ---------------------------------------------------------------------------

/// Rounded rect with a soft vertical gradient. The gradient mesh is inset
/// away from the rounded corners so it interpolates smoothly instead of
/// showing a hard band edge.
pub fn paint_sheen(
    painter: &egui::Painter,
    rect: Rect,
    rounding: Rounding,
    top: Color32,
    bottom: Color32,
) {
    painter.rect_filled(rect, rounding, bottom);
    let r = rounding.nw.max(rounding.ne).max(rounding.sw).max(rounding.se);
    let inner = Rect::from_min_max(
        egui::Pos2::new(rect.left() + r, rect.top() + 1.0),
        egui::Pos2::new(rect.right() - r, rect.bottom() - 1.0),
    );
    if inner.width() <= 1.0 || inner.height() <= 1.0 {
        return;
    }
    let mut mesh = egui::epaint::Mesh::default();
    mesh.colored_vertex(inner.left_top(), top);
    mesh.colored_vertex(inner.right_top(), top);
    mesh.colored_vertex(inner.right_bottom(), bottom);
    mesh.colored_vertex(inner.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// Deterministic hue from any string — used for artwork placeholders and
/// photo tiles so the same album/file always gets the same colour.
pub fn hue_of(seed: &str) -> f32 {
    let mut h: i32 = 0;
    for b in seed.bytes() {
        h = h.wrapping_mul(31).wrapping_add(b as i32);
    }
    (h.rem_euclid(360)) as f32
}

/// Minimal HSL → RGB. `h` in degrees, `s`/`l` in 0..=1.
pub fn hsl(h: f32, s: f32, l: f32) -> Color32 {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let to = |v: f32| ((v + m).clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgb(to(r), to(g), to(b))
}

/// Paint a placeholder artwork tile (no real artwork is cached on device).
pub fn paint_art(painter: &egui::Painter, rect: Rect, seed: &str, rounding: Rounding) {
    let h = hue_of(seed);
    paint_sheen(
        painter,
        rect,
        rounding,
        hsl(h, 0.38, 0.32),
        hsl((h + 40.0) % 360.0, 0.32, 0.15),
    );
    painter.rect_stroke(
        rect,
        rounding,
        Stroke::new(1.0, Color32::from_white_alpha(14)),
    );
}

/// Allocate a square artwork tile and paint it; returns the click response.
pub fn art_tile(ui: &mut Ui, size: f32, seed: &str) -> egui::Response {
    art_tile_with(ui, size, seed, None)
}

/// Album-cover tile: real cover art when we have a decoded texture, otherwise
/// the deterministic gradient placeholder.
pub fn art_tile_with(
    ui: &mut Ui,
    size: f32,
    seed: &str,
    tex: Option<&egui::TextureHandle>,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let rounding = Rounding::same(10.0);
        match tex {
            Some(tex) => paint_texture(ui.painter(), rect, tex, rounding),
            None => paint_art(ui.painter(), rect, seed, rounding),
        }
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Paint a decoded texture into `rect`, keeping the light border the
/// placeholder tiles use so covers sit in the layout the same way.
/// UV rect for center-cropping a texture to fill `rect`'s aspect
/// (cover-fit: no letterboxing, no distortion on non-square art).
pub fn cover_uv(rect: Rect, tex_size: Vec2) -> Rect {
    let tex_aspect = tex_size.x.max(1.0) / tex_size.y.max(1.0);
    let rect_aspect = rect.width().max(1.0) / rect.height().max(1.0);
    if tex_aspect > rect_aspect {
        let w = rect_aspect / tex_aspect;
        let x0 = (1.0 - w) / 2.0;
        Rect::from_min_max(egui::Pos2::new(x0, 0.0), egui::Pos2::new(x0 + w, 1.0))
    } else {
        let h = tex_aspect / rect_aspect;
        let y0 = (1.0 - h) / 2.0;
        Rect::from_min_max(egui::Pos2::new(0.0, y0), egui::Pos2::new(1.0, y0 + h))
    }
}

pub fn paint_texture(
    painter: &egui::Painter,
    rect: Rect,
    tex: &egui::TextureHandle,
    rounding: Rounding,
) {
    painter.add(egui::Shape::image(
        tex.id(),
        rect,
        cover_uv(rect, tex.size_vec2()),
        Color32::WHITE,
    ));
    painter.rect_stroke(
        rect,
        rounding,
        Stroke::new(1.0, Color32::from_white_alpha(24)),
    );
}

/// Full-width rail button. Returns true when clicked.
pub fn rail_button(ui: &mut Ui, label: &str, active: bool, enabled: bool) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let bg = if active {
            Some(Color32::from_rgb(0x1e, 0x20, 0x26))
        } else if resp.hovered() && enabled {
            Some(Color32::from_rgb(0x18, 0x1a, 0x1f))
        } else {
            None
        };
        if let Some(bg) = bg {
            ui.painter().rect_filled(rect, Rounding::same(6.0), bg);
        }
        let fg = if !enabled {
            TEXT_FAINT
        } else if active {
            TEXT
        } else {
            TEXT_BODY
        };
        ui.painter().text(
            rect.left_center() + Vec2::new(10.0, 0.0),
            egui::Align2::LEFT_CENTER,
            clip(label, 26),
            FontId::proportional(13.0),
            fg,
        );
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    enabled && resp.clicked()
}

/// Rail row with a leading icon, otherwise identical to [`rail_button`].
/// Used by the pinned Settings action so it matches the section nav.
pub fn rail_button_icon(
    ui: &mut Ui,
    icon: crate::gui::icons::Icon,
    label: &str,
    active: bool,
    enabled: bool,
) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let bg = if active {
            Some(Color32::from_rgb(0x1e, 0x20, 0x26))
        } else if resp.hovered() && enabled {
            Some(Color32::from_rgb(0x18, 0x1a, 0x1f))
        } else {
            None
        };
        if let Some(bg) = bg {
            ui.painter().rect_filled(rect, Rounding::same(6.0), bg);
        }
        let fg = if !enabled {
            TEXT_FAINT
        } else if active {
            TEXT
        } else {
            TEXT_BODY
        };
        crate::gui::icons::paint(
            ui.painter(),
            Rect::from_center_size(
                rect.left_center() + Vec2::new(18.0, 0.0),
                Vec2::splat(15.0),
            ),
            icon,
            fg,
        );
        ui.painter().text(
            rect.left_center() + Vec2::new(34.0, 0.0),
            egui::Align2::LEFT_CENTER,
            clip(label, 24),
            FontId::proportional(13.0),
            fg,
        );
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    enabled && resp.clicked()
}

/// Rail button in the accent (pink) primary style — used for the
/// Sync wizard entries in Music and Photos.
pub fn rail_button_icon_accent(
    ui: &mut Ui,
    icon: crate::gui::icons::Icon,
    label: &str,
    enabled: bool,
) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let bg = if !enabled {
            Color32::from_rgb(0x25, 0x27, 0x2e)
        } else if resp.hovered() {
            ACCENT_HI
        } else {
            ACCENT
        };
        ui.painter().rect_filled(rect, Rounding::same(6.0), bg);
        let fg = if enabled { Color32::WHITE } else { TEXT_FAINT };
        crate::gui::icons::paint(
            ui.painter(),
            Rect::from_center_size(
                rect.left_center() + Vec2::new(18.0, 0.0),
                Vec2::splat(15.0),
            ),
            icon,
            fg,
        );
        ui.painter().text(
            rect.left_center() + Vec2::new(34.0, 0.0),
            egui::Align2::LEFT_CENTER,
            clip(label, 24),
            FontId::proportional(13.0),
            fg,
        );
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    enabled && resp.clicked()
}

/// Thin outlined chip (used for counts / tags).
pub fn chip(ui: &mut Ui, text: &str, fg: Color32, bg: Color32) -> Rect {
    let font = FontId::proportional(11.0);
    let w = ui.fonts(|f| {
        f.layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE)
            .size()
            .x
    }) + 14.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 20.0), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().rect_filled(rect, Rounding::same(10.0), bg);
        ui.painter()
            .text(rect.center(), egui::Align2::CENTER_CENTER, text, font, fg);
    }
    rect
}
