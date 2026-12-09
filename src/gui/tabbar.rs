//! # Section tab bar
//!
//! Icon-led pill buttons across the top of the centre pane. Replaces the old
//! `selectable_value` pair — same information, much louder.

use eframe::egui::{
    Align2, Color32, CursorIcon, FontId, Pos2, Rect, Response, Rounding, Sense, Stroke, Ui, Vec2,
};

use super::icons::{self, Icon};
use super::{theme, FilesApp, Section};

struct TabSpec {
    section: Section,
    label: &'static str,
    icon: Icon,
    count: Option<String>,
    enabled: bool,
}

pub fn tab_bar(app: &mut FilesApp, ui: &mut Ui) {
    let music_count = app
        .catalog
        .as_ref()
        .map(|c| c.tracks.len().to_string());
    let photos_count = if app.photos.is_empty() {
        None
    } else {
        Some(app.photos.len().to_string())
    };

    let tabs = [
        TabSpec {
            section: Section::Music,
            label: "Music",
            icon: Icon::Music,
            count: music_count,
            enabled: true,
        },
        TabSpec {
            section: Section::Photos,
            label: "Photos",
            icon: Icon::Photos,
            count: photos_count,
            enabled: true,
        },
        TabSpec {
            section: Section::Contacts,
            label: "Contacts",
            icon: Icon::Contacts,
            count: None,
            enabled: true,
        },
        TabSpec {
            section: Section::Files,
            label: "Files",
            icon: Icon::Files,
            count: None,
            enabled: true,
        },
        TabSpec {
            section: Section::Backup,
            label: "Backup",
            icon: Icon::Backup,
            count: None,
            enabled: false,
        },
    ];

    let active = app.section;
    let mut picked = None;
    eframe::egui::ScrollArea::horizontal()
        .id_source("section_tabs")
        .scroll_bar_visibility(
            eframe::egui::containers::scroll_area::ScrollBarVisibility::AlwaysHidden,
        )
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 10.0);
                for spec in &tabs {
                    let is_active = spec.section == active;
                    let resp = pill(
                        ui,
                        spec.label,
                        spec.icon,
                        spec.count.as_deref(),
                        is_active,
                        spec.enabled,
                    );
                    if spec.enabled && resp.clicked() {
                        picked = Some(spec.section);
                    }
                    if !spec.enabled {
                        resp.on_hover_text("Coming next — iPhone backup to Linux");
                    }
                }
            });
        });
    if let Some(section) = picked {
        app.section = section;
    }
}

fn pill(
    ui: &mut Ui,
    label: &str,
    icon: Icon,
    count: Option<&str>,
    active: bool,
    enabled: bool,
) -> Response {
    let font = FontId::proportional(14.0);
    let count_font = FontId::proportional(11.0);

    let label_w = ui
        .fonts(|f| f.layout_no_wrap(label.to_owned(), font.clone(), Color32::WHITE).size().x);
    let count_w = count.map(|c| {
        ui.fonts(|f| {
            f.layout_no_wrap(c.to_owned(), count_font.clone(), Color32::WHITE)
                .size()
                .x
        })
    });

    const PAD: f32 = 15.0;
    const GAP: f32 = 8.0;
    const ICON: f32 = 16.0;
    let mut w = PAD * 2.0 + ICON + GAP + label_w;
    if let Some(cw) = count_w {
        w += 8.0 + cw + 12.0;
    }
    let h = 38.0;

    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), sense);
    if !ui.is_rect_visible(rect) {
        return resp;
    }

    let hovered = enabled && resp.hovered();
    let painter = ui.painter();

    if active {
        // Soft glow: two rings of translucent accent behind the pill.
        painter.rect_filled(rect.expand(4.0), Rounding::same(14.0), theme::ACCENT.gamma_multiply(0.10));
        painter.rect_filled(rect.expand(2.0), Rounding::same(12.0), theme::ACCENT.gamma_multiply(0.14));
        theme::paint_sheen(painter, rect, Rounding::same(10.0), theme::ACCENT_HI, theme::ACCENT);
        painter.rect_stroke(
            rect,
            Rounding::same(10.0),
            Stroke::new(1.0, theme::ACCENT_EDGE),
        );
    } else {
        let bg = if hovered {
            theme::PILL_HOVER
        } else {
            theme::PILL_BG
        };
        let border = if hovered {
            theme::PILL_BORDER_HOVER
        } else {
            theme::PILL_BORDER
        };
        let bg = if enabled { bg } else { bg.gamma_multiply(0.55) };
        painter.rect_filled(rect, Rounding::same(10.0), bg);
        painter.rect_stroke(rect, Rounding::same(10.0), Stroke::new(1.0, border));
    }

    let fg = if active {
        Color32::WHITE
    } else if !enabled {
        theme::TEXT_FAINT
    } else if hovered {
        theme::TEXT
    } else {
        theme::TEXT_MUTED
    };

    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + PAD + ICON / 2.0, rect.center().y),
        Vec2::splat(ICON),
    );
    icons::paint(painter, icon_rect, icon, fg);
    painter.text(
        Pos2::new(icon_rect.right() + GAP, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        fg,
    );

    if let (Some(c), Some(cw)) = (count, count_w) {
        let chip_w = cw + 14.0;
        let chip_rect = Rect::from_center_size(
            Pos2::new(rect.right() - PAD - chip_w / 2.0, rect.center().y),
            Vec2::new(chip_w, 20.0),
        );
        let chip_bg = if active {
            Color32::from_white_alpha(56)
        } else {
            Color32::from_white_alpha(26)
        };
        painter.rect_filled(chip_rect, Rounding::same(10.0), chip_bg);
        painter.text(
            chip_rect.center(),
            Align2::CENTER_CENTER,
            c,
            count_font,
            if active { Color32::WHITE } else { theme::TEXT_MUTED },
        );
    }

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}
