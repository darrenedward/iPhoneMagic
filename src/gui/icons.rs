//! # Painter icons
//!
//! Hand-drawn line icons in a 24×24 logical box, matching the inline SVGs the
//! prototype used in the section tab bar. Drawing them keeps the shape crisp
//! at any DPI and avoids depending on whatever emoji font egui picked up.

use eframe::egui::{self, Color32, Pos2, Rect, Shape, Stroke, Vec2};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Logo,
    Music,
    Photos,
    Contacts,
    Files,
    Backup,
    Search,
    Download,
    Refresh,
    Folder,
    Drive,
    Settings,
    Shield,
    Spark,
    Phone,
    Grid,
    List,
    Clock,
    Laptop,
    Star,
    Play,
    Pause,
    Prev,
    Next,
    Stop,
    Volume,
}

/// Paint `icon` centred in `rect` (expected square).
pub fn paint(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width().min(rect.height());
    if s <= 1.0 {
        return;
    }
    let k = s / 24.0;
    let o = rect.min;
    // Map prototype SVG coordinates (0..24) into the target rect.
    let p = |x: f32, y: f32| Pos2::new(o.x + x * k, o.y + y * k);
    let stroke = Stroke::new((1.7 * k).max(1.0), color);

    match icon {
        Icon::Logo => {
            // Mini app logo: phone outline + crimson music note
            // (colours hardcoded; `color` param unused for this one).
            let white = Color32::from_rgb(0xf2, 0xf3, 0xf7);
            let grey = Color32::from_rgb(0x8a, 0x8f, 0x9e);
            let accent = Color32::from_rgb(0xff, 0x43, 0x68);
            let phone_stroke = Stroke::new((1.6 * k).max(1.0), white);
            painter.rect_stroke(
                Rect::from_min_max(p(6.6, 2.5), p(17.4, 21.5)),
                egui::Rounding::same(2.2 * k),
                phone_stroke,
            );
            let dash = Stroke::new((1.2 * k).max(1.0), grey);
            line(painter, &[p(10.8, 4.6), p(13.2, 4.6)], dash);
            line(painter, &[p(10.8, 19.6), p(13.2, 19.6)], dash);
            // Oversized note so it stays readable at rail/taskbar
            // sizes (heads nearly touch the phone frame).
            let beam = [
                p(9.2, 7.9),
                p(15.1, 6.8),
                p(15.1, 9.5),
                p(9.2, 10.6),
            ];
            painter.add(Shape::convex_polygon(beam.to_vec(), accent, Stroke::NONE));
            for (x0, y0, x1, y1) in [(9.2, 7.9, 10.4, 15.8), (13.9, 6.8, 15.1, 15.0)] {
                painter.rect_filled(
                    Rect::from_min_max(p(x0, y0), p(x1, y1)),
                    egui::Rounding::same(0.3 * k),
                    accent,
                );
            }
            painter.circle_filled(p(9.1, 15.9), 1.95 * k, accent);
            painter.circle_filled(p(13.3, 15.1), 1.75 * k, accent);
        }
        Icon::Music => {
            line(painter, &[p(9.0, 18.0), p(9.0, 5.0), p(21.0, 3.0), p(21.0, 16.0)], stroke);
            painter.circle_stroke(p(6.0, 18.0), 3.0 * k, stroke);
            painter.circle_stroke(p(18.0, 16.0), 3.0 * k, stroke);
        }
        Icon::Photos => {
            painter.rect_stroke(
                Rect::from_min_max(p(3.0, 3.0), p(21.0, 21.0)),
                egui::Rounding::same(3.0 * k),
                stroke,
            );
            painter.circle_stroke(p(8.5, 8.5), 1.6 * k, stroke);
            line(painter, &[p(21.0, 15.5), p(16.3, 10.8), p(5.5, 21.6)], stroke);
        }
        Icon::Contacts => {
            painter.circle_stroke(p(12.0, 7.5), 4.2 * k, stroke);
            // Shoulders: half ellipse from (4,21) up over (12,14.2) to (20,21).
            let arc = arc_points(p(12.0, 21.0), 8.0 * k, 6.8 * k, std::f32::consts::PI, std::f32::consts::TAU, 14);
            line(painter, &arc, stroke);
        }
        Icon::Files => {
            let pts = [
                p(3.0, 19.5),
                p(3.0, 6.5),
                p(10.0, 6.5),
                p(12.5, 9.5),
                p(21.0, 9.5),
                p(21.0, 19.5),
            ];
            painter.add(Shape::closed_line(pts.to_vec(), stroke));
        }
        Icon::Backup => {
            // Down arrow into a tray: backup/restore glyph.
            line(painter, &[p(12.0, 3.0), p(12.0, 13.0)], stroke);
            line(painter, &[p(7.5, 9.5), p(12.0, 14.5), p(16.5, 9.5)], stroke);
            line(painter, &[p(5.0, 16.5), p(5.0, 20.5), p(19.0, 20.5), p(19.0, 16.5)], stroke);
        }
        Icon::Search => {
            painter.circle_stroke(p(10.5, 10.5), 6.5 * k, stroke);
            line(painter, &[p(15.5, 15.5), p(21.0, 21.0)], stroke);
        }
        Icon::Download => {
            line(painter, &[p(12.0, 3.0), p(12.0, 15.0)], stroke);
            line(painter, &[p(7.0, 10.0), p(12.0, 15.0), p(17.0, 10.0)], stroke);
            line(painter, &[p(4.0, 20.0), p(20.0, 20.0)], stroke);
        }
        Icon::Refresh => {
            let arc = arc_points(
                p(12.0, 12.0),
                8.0 * k,
                8.0 * k,
                -std::f32::consts::FRAC_PI_2 + 0.5,
                std::f32::consts::PI * 1.4,
                18,
            );
            line(painter, &arc, stroke);
            line(painter, &[p(12.0, 4.0), p(17.5, 5.5), p(16.0, 10.5)], stroke);
        }
        Icon::Folder => {
            let pts = [
                p(2.5, 19.0),
                p(2.5, 5.5),
                p(9.5, 5.5),
                p(12.0, 8.5),
                p(21.5, 8.5),
                p(21.5, 19.0),
            ];
            painter.add(Shape::closed_line(pts.to_vec(), stroke));
        }
        Icon::Drive => {
            painter.rect_stroke(
                Rect::from_min_max(p(3.0, 13.0), p(21.0, 20.0)),
                egui::Rounding::same(2.5 * k),
                stroke,
            );
            line(painter, &[p(5.0, 13.0), p(7.5, 4.0), p(16.5, 4.0), p(19.0, 13.0)], stroke);
            painter.circle_filled(p(17.0, 16.5), 1.2 * k, color);
        }
        Icon::Settings => {
            painter.circle_stroke(p(12.0, 12.0), 3.0 * k, stroke);
            let mut pts = [Pos2::ZERO; 8];
            for (i, slot) in pts.iter_mut().enumerate() {
                let a = (i as f32) * std::f32::consts::TAU / 8.0;
                *slot = p(12.0 + a.cos() * 8.0, 12.0 + a.sin() * 8.0);
            }
            for i in 0..8 {
                line(painter, &[pts[i], pts[(i + 1) % 8]], stroke);
            }
        }
        Icon::Shield => {
            let pts = [
                p(12.0, 2.5),
                p(19.5, 5.2),
                p(19.5, 11.0),
                p(12.0, 21.0),
                p(4.5, 11.0),
                p(4.5, 5.2),
            ];
            painter.add(Shape::closed_line(pts.to_vec(), stroke));
            line(painter, &[p(8.6, 11.4), p(11.0, 13.9), p(15.4, 9.2)], stroke);
        }
        Icon::Spark => {
            // Four-point star (prototype "spark" glyph): guided/wizard affordance.
            let pts = [
                p(12.0, 2.5),
                p(14.2, 9.8),
                p(21.5, 12.0),
                p(14.2, 14.2),
                p(12.0, 21.5),
                p(9.8, 14.2),
                p(2.5, 12.0),
                p(9.8, 9.8),
            ];
            painter.add(Shape::closed_line(pts.to_vec(), stroke));
        }
        Icon::Phone => {
            painter.rect_stroke(
                Rect::from_min_max(p(7.0, 2.5), p(17.0, 21.5)),
                egui::Rounding::same(2.5 * k),
                stroke,
            );
            line(painter, &[p(10.5, 18.5), p(13.5, 18.5)], stroke);
        }
        Icon::Grid => {
            for (x0, y0) in [(3.0, 3.0), (14.0, 3.0), (3.0, 14.0), (14.0, 14.0)] {
                painter.rect_stroke(
                    Rect::from_min_max(p(x0, y0), p(x0 + 7.0, y0 + 7.0)),
                    egui::Rounding::same(1.5 * k),
                    stroke,
                );
            }
        }
        Icon::List => {
            for y in [6.0, 12.0, 18.0] {
                painter.circle_filled(p(3.5, y), 1.1 * k, color);
                line(painter, &[p(8.0, y), p(21.0, y)], stroke);
            }
        }
        Icon::Clock => {
            painter.circle_stroke(p(12.0, 12.0), 9.0 * k, stroke);
            line(
                painter,
                &[p(12.0, 7.0), p(12.0, 12.0), p(15.5, 14.0)],
                stroke,
            );
        }
        Icon::Laptop => {
            painter.rect_stroke(
                Rect::from_min_max(p(4.0, 4.0), p(20.0, 15.0)),
                egui::Rounding::same(1.5 * k),
                stroke,
            );
            let base = [
                p(2.5, 19.0),
                p(4.5, 15.5),
                p(19.5, 15.5),
                p(21.5, 19.0),
            ];
            painter.add(Shape::closed_line(base.to_vec(), stroke));
        }
        Icon::Star => {
            let pts = [
                p(12.0, 2.5),
                p(14.8, 8.6),
                p(21.3, 9.3),
                p(16.2, 13.6),
                p(17.8, 20.0),
                p(12.0, 16.4),
                p(6.2, 20.0),
                p(7.8, 13.6),
                p(2.7, 9.3),
                p(9.2, 8.6),
            ];
            painter.add(Shape::closed_line(pts.to_vec(), stroke));
        }
        Icon::Play => {
            let pts = [p(7.0, 4.5), p(19.5, 12.0), p(7.0, 19.5)];
            painter.add(Shape::convex_polygon(pts.to_vec(), color, Stroke::NONE));
        }
        Icon::Pause => {
            for x in [7.0, 14.0] {
                painter.rect_filled(
                    Rect::from_min_max(p(x, 5.0), p(x + 3.0, 19.0)),
                    egui::Rounding::same(1.0 * k),
                    color,
                );
            }
        }
        Icon::Prev => {
            painter.rect_filled(
                Rect::from_min_max(p(4.0, 5.0), p(6.5, 19.0)),
                egui::Rounding::same(1.0 * k),
                color,
            );
            let pts = [p(19.0, 5.0), p(19.0, 19.0), p(8.0, 12.0)];
            painter.add(Shape::convex_polygon(pts.to_vec(), color, Stroke::NONE));
        }
        Icon::Next => {
            painter.rect_filled(
                Rect::from_min_max(p(17.5, 5.0), p(20.0, 19.0)),
                egui::Rounding::same(1.0 * k),
                color,
            );
            let pts = [p(5.0, 5.0), p(5.0, 19.0), p(16.0, 12.0)];
            painter.add(Shape::convex_polygon(pts.to_vec(), color, Stroke::NONE));
        }
        Icon::Stop => {
            painter.rect_filled(
                Rect::from_min_max(p(6.0, 6.0), p(18.0, 18.0)),
                egui::Rounding::same(1.5 * k),
                color,
            );
        }
        Icon::Volume => {
            let body = [
                p(3.0, 9.0),
                p(8.0, 9.0),
                p(13.0, 5.0),
                p(13.0, 19.0),
                p(8.0, 15.0),
                p(3.0, 15.0),
            ];
            painter.add(Shape::convex_polygon(body.to_vec(), color, Stroke::NONE));
            let arc1 = arc_points(
                p(13.0, 12.0),
                4.0 * k,
                5.5 * k,
                -0.9,
                0.9,
                8,
            );
            line(painter, &arc1, stroke);
            let arc2 = arc_points(
                p(13.0, 12.0),
                7.0 * k,
                9.0 * k,
                -0.9,
                0.9,
                8,
            );
            line(painter, &arc2, stroke);
        }
    }
}

fn line(painter: &egui::Painter, pts: &[Pos2], stroke: Stroke) {
    painter.add(Shape::line(pts.to_vec(), stroke));
}

fn arc_points(center: Pos2, rx: f32, ry: f32, a0: f32, a1: f32, n: usize) -> Vec<Pos2> {
    (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let a = a0 + (a1 - a0) * t;
            Pos2::new(center.x + rx * a.cos(), center.y + ry * a.sin())
        })
        .collect()
}

/// Icon + text button used in the toolbars. Returns its response.
pub fn icon_button(ui: &mut egui::Ui, icon: Icon, label: &str) -> egui::Response {
    let font = egui::FontId::proportional(12.0);
    let text_w = ui.fonts(|f| {
        f.layout_no_wrap(label.to_owned(), font.clone(), Color32::WHITE)
            .size()
            .x
    });
    let w = 16.0 + 7.0 + text_w + 20.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let bg = if resp.hovered() {
            crate::gui::theme::PILL_HOVER
        } else {
            crate::gui::theme::PILL_BG
        };
        let border = if resp.hovered() {
            crate::gui::theme::PILL_BORDER_HOVER
        } else {
            crate::gui::theme::PILL_BORDER
        };
        ui.painter()
            .rect_filled(rect, egui::Rounding::same(8.0), bg);
        ui.painter()
            .rect_stroke(rect, egui::Rounding::same(8.0), Stroke::new(1.0, border));
        let fg = if resp.hovered() {
            crate::gui::theme::TEXT
        } else {
            crate::gui::theme::TEXT_BODY
        };
        paint(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(rect.left() + 10.0 + 8.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            icon,
            fg,
        );
        ui.painter().text(
            Pos2::new(rect.left() + 33.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            font,
            fg,
        );
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}
