//! # Phone artists view
//!
//! Grouped browser for the catalogue's artists (rail iPhone Library ->
//! Artists). Each row shows the artist's first album cover, album and
//! song counts; clicking a row opens the library table filtered to
//! that artist (via the shared search text, like album-card clicks).

use eframe::egui::{self, Align, Layout, RichText, Rounding, ScrollArea, Sense, TextEdit, Ui, Vec2};

use crate::gui::theme;
use crate::gui::worker::Cmd;
use crate::gui::{FilesApp, MusicFilter, MusicView};

use super::super::music_helpers::display_name;

struct ArtistRow {
    /// Raw catalogue name (used for the track filter on click).
    raw_name: String,
    tracks: usize,
    albums: usize,
    /// (album sync_id, artwork AFC path) of the first covered album.
    cover: Option<(u64, Option<String>)>,
}

fn artist_rows(app: &FilesApp) -> Vec<ArtistRow> {
    let Some(cat) = app.catalog.as_ref() else {
        return Vec::new();
    };
    let mut rows: Vec<ArtistRow> = cat
        .artists
        .iter()
        .map(|a| {
            let mut albums = 0usize;
            let mut cover = None;
            for al in &cat.albums {
                if al.artist_sync_id == a.sync_id
                    || al.artist_name.trim().eq_ignore_ascii_case(a.name.trim())
                {
                    albums += 1;
                    if cover.is_none() && al.artwork_path.is_some() {
                        cover = Some((al.sync_id, al.artwork_path.clone()));
                    }
                }
            }
            ArtistRow {
                raw_name: a.name.clone(),
                tracks: a.live_track_count,
                albums,
                cover,
            }
        })
        .collect();
    rows.sort_by(|x, y| {
        x.raw_name
            .trim()
            .to_lowercase()
            .cmp(&y.raw_name.trim().to_lowercase())
    });
    rows
}

pub fn phone_artists_ui(app: &mut FilesApp, ui: &mut Ui) -> Option<Cmd> {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            theme::h1(ui, "Artists");
            let subtitle = match app.catalog.as_ref() {
                Some(c) => format!(
                    "{} artists · {} songs on iPhone",
                    c.artists.len(),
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
                .hint_text("Search artists")
                .margin(Vec2::new(10.0, 6.0)),
        );
    });
    ui.add_space(10.0);

    if app.catalog.is_none() {
        ui.vertical_centered(|ui| {
            theme::meta(ui, "Load the iPhone library first (Music -> Reload).");
        });
        return None;
    }

    let needle = app.search.trim().to_lowercase();
    let rows: Vec<ArtistRow> = artist_rows(app)
        .into_iter()
        .filter(|r| needle.is_empty() || r.raw_name.to_lowercase().contains(&needle))
        .collect();

    theme::section_label(ui, &format!("Artists · {}", rows.len()));
    ui.add_space(6.0);

    ScrollArea::vertical()
        .id_source("phone_artists")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for row in &rows {
                // Request the cover once, like album cards do.
                if let Some((sync_id, Some(path))) = &row.cover {
                    if !app.artwork.contains_key(sync_id)
                        && !app.artwork_requested.contains(sync_id)
                    {
                        app.artwork_requested.insert(*sync_id);
                        app.send_cmd(Cmd::Artwork {
                            album_sync_id: *sync_id,
                            path: path.clone(),
                        });
                    }
                }
                let tex = row
                    .cover
                    .as_ref()
                    .and_then(|(sync_id, _)| app.artwork.get(sync_id).cloned());
                let (rect, resp) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 44.0),
                    Sense::click(),
                );
                let mut tile_clicked = false;
                if ui.is_rect_visible(rect) {
                    if resp.hovered() {
                        ui.painter()
                            .rect_filled(rect, Rounding::same(6.0), theme::ROW_HOVER);
                    }
                    let mut child = ui.child_ui(rect, Layout::left_to_right(Align::Center));
                    child.spacing_mut().item_spacing.x = 0.0;
                    child.add_space(6.0);
                    let seed = format!("artist|{}", row.raw_name);
                    let tile_resp = theme::art_tile_with(&mut child, 32.0, &seed, tex.as_ref());
                    child.add_space(10.0);
                    child.vertical(|child| {
                        child.label(
                            RichText::new(display_name(&row.raw_name))
                                .size(14.0)
                                .color(theme::TEXT_BODY),
                        );
                        child.label(
                            RichText::new(format!(
                                "{} albums · {} songs",
                                row.albums, row.tracks
                            ))
                            .size(11.0)
                            .color(theme::TEXT_DIM),
                        );
                    });
                    tile_clicked = tile_resp.clicked();
                }
                if resp.clicked() || tile_clicked {
                    // Open the track table filtered to this artist.
                    // Unknown/empty artists have no usable name to
                    // filter by, so they just open the full table.
                    let name = row.raw_name.trim();
                    app.search = if name.is_empty()
                        || name.eq_ignore_ascii_case("[unknown]")
                        || name.eq_ignore_ascii_case("unknown")
                    {
                        String::new()
                    } else {
                        name.to_string()
                    };
                    app.music_filter = MusicFilter::All;
                    app.music_view = MusicView::Library;
                }
            }
            ui.add_space(12.0);
        });

    None
}
