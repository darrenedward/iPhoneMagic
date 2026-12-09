//! Horizontal album strip above the track table.

use eframe::egui::{Align, Layout, RichText, ScrollArea, Ui, Vec2};

use crate::catalog::{AlbumJson, CatalogJson};
use crate::gui::theme;
use crate::gui::worker::Cmd;
use crate::gui::FilesApp;

use super::super::music_helpers::display_name;

pub fn filtered_albums<'a>(cat: &'a CatalogJson, needle: &str) -> Vec<&'a AlbumJson> {
    cat.albums
        .iter()
        .filter(|a| {
            needle.is_empty()
                || a.name.to_lowercase().contains(needle)
                || a.artist_name.to_lowercase().contains(needle)
        })
        .take(30)
        .collect()
}

pub fn album_strip(app: &mut FilesApp, ui: &mut Ui, albums: &[&AlbumJson]) {
    theme::section_label(ui, "Albums");
    ui.add_space(4.0);
    ScrollArea::horizontal()
        .id_source("album_strip")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                for album in albums {
                    album_card(app, ui, album);
                }
            });
        });
}

fn album_card(app: &mut FilesApp, ui: &mut Ui, album: &AlbumJson) {
    let w = 152.0;
    ui.allocate_ui_with_layout(
        Vec2::new(w, 212.0),
        Layout::top_down(Align::LEFT),
        |ui| {
            ui.set_max_width(w);
            let seed = format!("{}|{}", album.name, album.artist_name);
            if !app.artwork.contains_key(&album.sync_id)
                && !app.artwork_requested.contains(&album.sync_id)
            {
                if let Some(path) = album.artwork_path.clone() {
                    app.artwork_requested.insert(album.sync_id);
                    app.send_cmd(Cmd::Artwork {
                        album_sync_id: album.sync_id,
                        path,
                    });
                }
            }
            let tex = app.artwork.get(&album.sync_id).cloned();
            let resp = theme::art_tile_with(ui, w, &seed, tex.as_ref());
            ui.add_space(6.0);
            let name = if album.name.trim().is_empty() {
                "(untitled)".to_string()
            } else {
                album.name.clone()
            };
            ui.label(
                RichText::new(theme::clip(&name, 19))
                    .size(13.0)
                    .strong()
                    .color(theme::TEXT_BODY),
            );
            ui.label(
                RichText::new(format!(
                    "{} · {} trk",
                    theme::clip(display_name(&album.artist_name), 16),
                    album.live_track_count
                ))
                .size(11.0)
                .color(theme::TEXT_DIM),
            );
            if resp.clicked() {
                app.search = album.name.clone();
            }
        },
    );
}
