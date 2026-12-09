//! # Music section
//!
//! Option A is the default surface: title row (direction segmented control +
//! sync action), search/plan tools row, album strip, dense track table. The
//! guided wizard (prototype C) is an opt-in sub-view from the rail menu or
//! the toolbar button; both launch the shared progress window/state.
//!
//! Layout of this module (each file stays under the 500-line cap):
//! `table` rows/header, `albums` strip, `scan` local-folder diff,
//! `wizard` guided flow, `progress` sync progress window.

pub mod albums;
pub mod phone_albums;
pub mod phone_artists;
pub mod local;
pub mod local_albums;
pub mod playlists;
pub mod progress;
pub mod scan;
pub mod table;
pub mod wizard;
pub mod wizard_preview;
pub mod wizard_sync;

use eframe::egui::{self, Align, Layout, RichText, ScrollArea, Sense, TextEdit, Ui, Vec2};

use crate::gui::icons::{self, Icon};
use crate::gui::settings::SyncDirection;
use crate::gui::theme;
use crate::gui::worker::Cmd;
use crate::gui::{FilesApp, MusicView};

pub fn music_ui(app: &mut FilesApp, ui: &mut Ui) -> Option<Cmd> {
    app.ensure_local_scan();
    if app.sync_progress.as_ref().map(|p| p.open).unwrap_or(false)
        && app.music_view != MusicView::Wizard
    {
        progress::panel(app, ui);
        return None;
    }
    if app.music_view == MusicView::Wizard {
        wizard::wizard_ui(app, ui);
        return None;
    }
    if app.music_view == MusicView::Local {
        return local::local_ui(app, ui);
    }
    if app.music_view == MusicView::Playlists {
        return playlists::playlists_ui(app, ui);
    }
    if app.music_view == MusicView::PhoneArtists {
        return phone_artists::phone_artists_ui(app, ui);
    }
    if app.music_view == MusicView::PhoneAlbums {
        return phone_albums::phone_albums_ui(app, ui);
    }
    library_ui(app, ui)
}

fn plan_text(app: &FilesApp) -> String {
    let dir = app.settings.music_sync_direction;
    if app.settings.music_dir.as_os_str().is_empty() {
        return "Set a music folder in Settings to sync".into();
    }
    if !app.settings.acknowledged_backup {
        return "Acknowledge a backup in Settings -> Safety to enable sync".into();
    }
    match &app.local_scan {
        Some(scan) => {
            let c = scan::counts_for(dir, scan);
            match dir {
                SyncDirection::LocalToPhone => format!("≈{} to add · 0 to remove", c.add),
                SyncDirection::PhoneToLocal => format!("≈{} to export · 0 to remove", c.add),
                SyncDirection::TwoWay => format!("≈{} changes · 0 removals", c.add),
            }
        }
        None => "additive only · nothing deleted".into(),
    }
}

fn library_ui(app: &mut FilesApp, ui: &mut Ui) -> Option<Cmd> {
    let mut pending = None;

    // ---- Header: title/subtitle left. Sync lives in the rail wizard
    // (direction picker in Settings); library reload is in the inspector.
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            theme::h1(ui, "Music");
            let subtitle = match app.catalog.as_ref() {
                Some(c) => {
                    let bytes: u64 = c.tracks.iter().map(|t| t.file_size).sum();
                    format!(
                        "{} songs · {} albums · {} on iPhone",
                        c.tracks.len(),
                        c.albums.len(),
                        theme::fmt_bytes(bytes)
                    )
                }
                None => "No library loaded".to_string(),
            };
            theme::meta(ui, &subtitle);
        });
    });

    // ---- Tools row: search + additive chip + legend + wizard; plan below.
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.add_sized(
            [250.0, 32.0],
            TextEdit::singleline(&mut app.search)
                .hint_text("Search songs, artists, albums")
                .margin(Vec2::new(10.0, 6.0)),
        );
        if app.local_scan.is_some() {
            ui.add_space(4.0);
            table::presence_legend(ui);
        }
    });
    ui.horizontal(|ui| {
        ui.add_space(2.0);
        ui.label(RichText::new(plan_text(app)).size(11.0).color(theme::TEXT_DIM));
    });

    let Some(cat) = app.catalog.clone() else {
        ui.add_space(30.0);
        empty_state(app, ui);
        return pending;
    };

    let needle = app.search.trim().to_lowercase();
    let albums = albums::filtered_albums(&cat, &needle);
    if !albums.is_empty() {
        ui.add_space(16.0);
        albums::album_strip(app, ui, &albums);
    }

    ui.add_space(18.0);
    let mut rows = table::filtered_tracks(&cat, app.music_filter, &needle, app.local_scan.as_ref());
    table::sort_rows(&cat, &mut rows, app.sort_col, app.sort_asc);

    ui.horizontal(|ui| {
        theme::section_label(ui, &format!("All tracks · {}", rows.len()));
        if !rows.is_empty() {
            let all_sel = rows
                .iter()
                .all(|&i| app.selected_tracks.contains(&cat.tracks[i].sync_id));
            let mut all_copy = all_sel;
            if ui.checkbox(&mut all_copy, "Select all").clicked() {
                if all_sel {
                    for &i in &rows {
                        app.selected_tracks.remove(&cat.tracks[i].sync_id);
                    }
                } else {
                    app.selected_tracks =
                        rows.iter().map(|&i| cat.tracks[i].sync_id).collect();
                }
            }
        }
        if app.selected_tracks.len() > 1 {
            ui.label(
                RichText::new(format!("{} selected", app.selected_tracks.len()))
                    .size(11.0)
                    .color(theme::TEXT_DIM),
            );
            if ui.button("Clear").clicked() {
                app.selected_tracks.clear();
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let dot = if needle.is_empty() {
                String::new()
            } else {
                format!("filter: “{}”", theme::clip(&app.search, 24))
            };
            ui.label(RichText::new(dot).size(11.0).color(theme::TEXT_FAINT));
        });
    });
    ui.add_space(4.0);

    let widths = table::Widths::for_ui(ui);
    table::sort_header(app, ui, widths);

    if rows.is_empty() {
        ui.add_space(20.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("No tracks match this view.")
                    .size(13.0)
                    .color(theme::TEXT_DIM),
            );
        });
        return pending;
    }

    ScrollArea::vertical()
        .id_source("track_table")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for idx in rows {
                if let Some(cmd) = table::track_row(app, ui, idx, &cat.tracks[idx], &widths) {
                    pending = Some(cmd);
                }
            }
            ui.add_space(12.0);
        });

    pending
}

fn empty_state(app: &mut FilesApp, ui: &mut Ui) {
    ui.vertical_centered(|ui| {
        ui.add_space(40.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
        icons::paint(ui.painter(), rect, Icon::Music, theme::TEXT_FAINT);
        ui.add_space(12.0);
        ui.label(
            RichText::new(if app.connected {
                "No library loaded"
            } else {
                "Connect a device to load your library"
            })
            .size(15.0)
            .strong()
            .color(theme::TEXT_BODY),
        );
        ui.add_space(4.0);
        theme::meta(
            ui,
            "iPhoneMagic pulls MediaLibrary.sqlitedb, normalizes it off-device, then reads it back.",
        );
        ui.add_space(14.0);
        if ui
            .add_sized([160.0, 30.0], egui::Button::new("Load library"))
            .clicked()
        {
            app.status = "fetching library…".into();
            app.send_cmd(Cmd::Catalog);
        }
    });
}
