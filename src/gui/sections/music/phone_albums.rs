//! # Phone albums view
//!
//! Grid of the catalogue's albums (rail iPhone Library -> Albums).
//! Each card shows the album cover (pulled from the device on demand,
//! like the strip on the Songs page); clicking a card opens the track
//! table filtered to that album (via the shared search text).

use eframe::egui::{self, Align, Layout, RichText, ScrollArea, TextEdit, Ui, Vec2};

use crate::catalog::AlbumJson;
use crate::gui::theme;
use crate::gui::worker::Cmd;
use crate::gui::{FilesApp, MusicFilter, MusicView};

use super::super::music_helpers::display_name;

pub fn phone_albums_ui(app: &mut FilesApp, ui: &mut Ui) -> Option<Cmd> {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            theme::h1(ui, "Albums");
            let subtitle = match app.catalog.as_ref() {
                Some(c) => format!(
                    "{} albums · {} songs on iPhone",
                    c.albums.len(),
                    c.tracks.len()
                ),
                None => "No library loaded".to_string(),
            };
            theme::meta(ui, &subtitle);
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add_sized([150.0, 32.0], egui::Button::new("iPhone library"))
                .clicked()
            {
                app.music_view = MusicView::Library;
            }
        });
    });

    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.add_sized(
            [250.0, 32.0],
            TextEdit::singleline(&mut app.search)
                .hint_text("Search albums, artists")
                .margin(Vec2::new(10.0, 6.0)),
        );
    });
    ui.add_space(10.0);

    let Some(cat) = app.catalog.clone() else {
        ui.vertical_centered(|ui| {
            theme::meta(ui, "Load the iPhone library first (Music -> Reload).");
        });
        return None;
    };

    let needle = app.search.trim().to_lowercase();
    let mut albums: Vec<&AlbumJson> = cat
        .albums
        .iter()
        .filter(|a| {
            needle.is_empty()
                || a.name.to_lowercase().contains(&needle)
                || a.artist_name.to_lowercase().contains(&needle)
        })
        .collect();
    // Named albums first (empty names would otherwise lead the grid).
    albums.sort_by(|a, b| {
        a.name
            .trim()
            .is_empty()
            .cmp(&b.name.trim().is_empty())
            .then_with(|| {
                a.name
                    .trim()
                    .to_lowercase()
                    .cmp(&b.name.trim().to_lowercase())
            })
            .then_with(|| {
                a.artist_name
                    .trim()
                    .to_lowercase()
                    .cmp(&b.artist_name.trim().to_lowercase())
            })
    });

    theme::section_label(ui, &format!("Albums · {}", albums.len()));
    ui.add_space(6.0);

    ScrollArea::vertical()
        .id_source("phone_albums")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let avail = ui.available_width();
            let cols = ((avail / 168.0) as usize).max(1);
            for chunk in albums.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    for album in chunk {
                        album_grid_card(app, ui, album);
                    }
                });
                ui.add_space(16.0);
            }
        });

    None
}

fn album_grid_card(app: &mut FilesApp, ui: &mut Ui, album: &AlbumJson) {
    let w = 152.0;
    let resp = ui.allocate_ui_with_layout(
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
            let tile_resp = theme::art_tile_with(ui, w, &seed, tex.as_ref());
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
            tile_resp
        },
    );
    if resp.inner.clicked() {
        // Open the track table filtered to this album (untitled albums
        // filter by artist instead, since the name matches nothing).
        let name = album.name.trim();
        app.search = if name.is_empty() {
            album.artist_name.trim().to_string()
        } else {
            name.to_string()
        };
        app.music_filter = MusicFilter::All;
        app.music_view = MusicView::Library;
    }
}
