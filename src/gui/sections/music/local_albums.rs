//! # Local albums grid
//!
//! Local Library -> Albums view: one cover card per (artist, album)
//! group of the filtered local files. Covers come from the shared
//! per-album embedded-art cache in `local` (extracted lazily once a
//! card scrolls into view); clicking a card opens the Songs table
//! filtered to that album.

use eframe::egui::{Align, Layout, RichText, ScrollArea, Ui, Vec2};

use crate::gui::theme;
use crate::gui::FilesApp;

use super::local::{cover_key, file_album, file_artist, local_cover};
use super::scan::LocalFile;

/// Local Albums mode: one card per (artist, album) group of the
/// filtered files, cover first. Cards extract their cover only once
/// scrolled into view (cached per album in `local_art`).
pub(crate) fn local_albums_grid(
    app: &mut FilesApp,
    ui: &mut Ui,
    rows: &[&LocalFile],
    scan: &crate::gui::sections::music::scan::LocalScan,
) {
    // Group by normalized artist|album, keeping a first file per group
    // for display text + cover extraction.
    let mut groups: Vec<(String, &LocalFile, usize)> = Vec::new();
    for f in rows {
        let key = cover_key(f, &scan.dir);
        match groups.iter_mut().find(|(k, _, _)| *k == key) {
            Some((_, _, n)) => *n += 1,
            None => groups.push((key, f, 1)),
        }
    }
    // "(no album)" group (root files) sorts last, named albums first.
    groups.sort_by(|a, b| {
        let an = file_album(a.1, &scan.dir);
        let bn = file_album(b.1, &scan.dir);
        (an == "-")
            .cmp(&(bn == "-"))
            .then_with(|| an.to_lowercase().cmp(&bn.to_lowercase()))
            .then_with(|| {
                file_artist(a.1)
                    .to_lowercase()
                    .cmp(&file_artist(b.1).to_lowercase())
            })
    });

    theme::section_label(ui, &format!("Albums · {}", groups.len()));
    ui.add_space(6.0);

    ScrollArea::vertical()
        .id_source("local_albums")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let avail = ui.available_width();
            let cols = ((avail / 168.0) as usize).max(1);
            for chunk in groups.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    for (_, first, n) in chunk {
                        local_album_card(app, ui, first, *n, scan);
                    }
                });
                ui.add_space(16.0);
            }
            ui.add_space(12.0);
        });
}

fn local_album_card(
    app: &mut FilesApp,
    ui: &mut Ui,
    first: &LocalFile,
    track_count: usize,
    scan: &crate::gui::sections::music::scan::LocalScan,
) {
    let w = 152.0;
    let key = cover_key(first, &scan.dir);
    let tex = app.local_art.get(&key).cloned().flatten();
    let seed = format!("{}|{}", file_album(first, &scan.dir), file_artist(first));
    let resp = ui.allocate_ui_with_layout(
        Vec2::new(w, 212.0),
        Layout::top_down(Align::LEFT),
        |ui| {
            ui.set_max_width(w);
            let tile_resp = theme::art_tile_with(ui, w, &seed, tex.as_ref());
            ui.add_space(6.0);
            let album_disp = file_album(first, &scan.dir);
            let album_disp = if album_disp == "-" {
                "(no album)".to_string()
            } else {
                album_disp
            };
            ui.label(
                RichText::new(theme::clip(&album_disp, 19))
                    .size(13.0)
                    .strong()
                    .color(theme::TEXT_BODY),
            );
            ui.label(
                RichText::new(format!(
                    "{} · {} trk",
                    theme::clip(&file_artist(first), 16),
                    track_count
                ))
                .size(11.0)
                .color(theme::TEXT_DIM),
            );
            tile_resp
        },
    );
    // Extract the cover lazily once the card is on screen; the tile
    // paints the placeholder this frame and the real cover next frame.
    if !app.local_art.contains_key(&key) && ui.is_rect_visible(resp.response.rect) {
        let ctx = ui.ctx().clone();
        local_cover(app, &ctx, first, &scan.dir);
        ui.ctx().request_repaint();
    }
    if resp.inner.clicked() {
        // Drill into the track table filtered to this album.
        let album = file_album(first, &scan.dir);
        app.search = if album == "-" {
            file_artist(first)
        } else {
            album
        };
        app.local_sort = 0;
        app.local_computer_only = false;
    }
}
