//! # Left rail
//!
//! Always-visible device block at the top, then navigation scoped to the
//! active section. The section tabs live in the centre pane, so this rail
//! only ever describes "where inside this section am I".

use eframe::egui::{self, Align, Align2, Button, FontId, Layout, Pos2, Rect, RichText, Sense, Shape, Stroke, TextEdit, Ui, Vec2};

use super::icons::{self, Icon};
use super::sections::files::SHORTCUTS;
use super::{theme, FilesApp, MusicFilter, MusicView, Section};

pub fn rail(app: &mut FilesApp, ui: &mut Ui) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(56.0), Sense::hover());
        icons::paint(ui.painter(), rect, Icon::Logo, egui::Color32::WHITE);
        ui.vertical(|ui| {
            // Optically centre the two-line text against the 56px icon.
            ui.add_space(9.0);
            ui.label(
                RichText::new("iPhoneMagic")
                    .size(17.0)
                    .strong()
                    .color(theme::ACCENT_HI),
            );
            ui.label(RichText::new("iOS manager").size(11.0).color(theme::TEXT_FAINT));
        });
    });
    ui.add_space(22.0);

    device_block(app, ui);
    ui.add_space(12.0);

    // Scrollable nav area takes all remaining vertical space except a
    // reserved 40px footer for Settings + status.
    let footer_h = 52.0;
    // Contacts also pins its Sync section above the footer.
    let footer_h = if app.section == Section::Contacts {
        footer_h + 78.0
    } else {
        footer_h
    };
    let nav_h = (ui.available_height() - footer_h).max(80.0);
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .max_height(nav_h)
        .show(ui, |ui| match app.section {
            Section::Music => music_nav(app, ui),
            Section::Photos => photos_nav(app, ui),
            Section::Contacts => contacts_nav(app, ui),
            Section::Files => files_nav(app, ui),
            Section::Backup => {
                theme::section_label(ui, "Backup");
                theme::meta(ui, "Coming next — full iPhone backup to Linux.");
            }
            Section::Settings => {}
        });

    if app.section == Section::Contacts {
        contacts_sync_section(app, ui);
    }

    // Footer: Settings row + status, pinned to the bottom.
    ui.separator();
    if theme::rail_button_icon(
        ui,
        Icon::Settings,
        "Settings",
        app.section == Section::Settings,
        true,
    ) {
        app.section = Section::Settings;
    }
    ui.add_space(2.0);
    let short = theme::clip(&app.status, 30);
    ui.label(RichText::new(short).size(10.0).color(theme::TEXT_FAINT))
        .on_hover_text(&app.status);
}

fn device_block(app: &mut FilesApp, ui: &mut Ui) {
    // Prototype-style device card: phone glyph, model + iOS/status, dot.
    let (name, sub) = match &app.device_card {
        Some(c) => (
            c.name.clone(),
            match &c.ios {
                Some(v) => format!("iOS {v} · connected"),
                None => "connected".to_string(),
            },
        ),
        None => (
            "No device".to_string(),
            if app.connected {
                "connected".to_string()
            } else {
                "not connected".to_string()
            },
        ),
    };
    egui::Frame::none()
        .fill(theme::FIELD_BG)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .rounding(egui::Rounding::same(10.0))
        .inner_margin(egui::Margin::same(10.0))
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                crate::gui::icons::paint(
                    ui.painter(),
                    rect,
                    Icon::Phone,
                    if app.connected {
                        theme::TEXT_DIM
                    } else {
                        theme::TEXT_FAINT
                    },
                );
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(
                        RichText::new(theme::clip(&name, 22))
                            .size(13.0)
                            .strong()
                            .color(theme::TEXT),
                    );
                    ui.label(
                        RichText::new(theme::clip(&sub, 27))
                            .size(10.5)
                            .color(theme::TEXT_FAINT),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(10.0, 16.0), Sense::hover());
                    if ui.is_rect_visible(r) {
                        let color = if app.connected { theme::OK } else { theme::ERR };
                        ui.painter().circle_filled(r.center(), 3.5, color);
                    }
                });
            });
        });
    if !app.connected {
        ui.add_space(6.0);
        ui.add(
            TextEdit::singleline(&mut app.device_field)
                .hint_text("UDID · blank = auto")
                .font(FontId::proportional(11.0))
                .desired_width(f32::INFINITY),
        );
    }
    ui.add_space(6.0);
    let label = if app.connected { "Reconnect" } else { "Connect" };
    if ui
        .add_sized([ui.available_width(), 28.0], Button::new(label))
        .clicked()
    {
        app.action_connect();
    }
}

fn music_nav(app: &mut FilesApp, ui: &mut Ui) {
    // Snapshot counts up front so rows can mutate `app` without borrow fights.
    let (tracks, albums, artists, recent, top, _on_device, phone_bytes, _schema) =
        match app.catalog.as_ref() {
            Some(c) => {
                let recent = c
                    .tracks
                    .iter()
                    .filter(|t| t.playback.play_count_recent > 0 || t.playback.has_been_played)
                    .count();
                let top = c.tracks.iter().filter(|t| t.playback.user_rating >= 80).count();
                let on_device = c
                    .tracks
                    .iter()
                    .filter(|t| t.available_locally && t.afc_path.is_some())
                    .count();
                let bytes: u64 = c.tracks.iter().map(|t| t.file_size).sum();
                (
                    c.tracks.len(),
                    c.albums.len(),
                    c.artists.len(),
                    recent,
                    top,
                    on_device,
                    bytes,
                    Some(c.db_user_version),
                )
            }
            None => (0, 0, 0, 0, 0, 0, 0, None),
        };
    let local = app.local_scan.as_ref().map(|s| {
        (
            s.files.len(),
            s.matched_count(),
            s.local_only.len(),
            s.phone_only.len(),
            s.files.iter().map(|f| f.size).sum::<u64>(),
            s.album_count,
            s.artist_count,
        )
    });
    let has_catalog = app.catalog.is_some();

    // --- Device library (top) ---
    let iphone_heading = if has_catalog {
        format!("iPhone Library ({})", theme::fmt_bytes(phone_bytes))
    } else {
        "iPhone Library".to_string()
    };
    if group_heading(ui, &iphone_heading, !app.settings.collapsed_iphone, Icon::Phone) {
        app.settings.collapsed_iphone = !app.settings.collapsed_iphone;
        let _ = app.settings.save();
    }
    let pick = |app: &mut FilesApp, f: MusicFilter| {
        app.music_filter = f;
        app.music_view = crate::gui::MusicView::Library;
    };
    if !app.settings.collapsed_iphone {
    // Prototype order: catalogue shape first (Songs drives the table;
    // Albums/Artists/Playlists are counts until those views exist), then
    // the playable filters underneath.
    // Highlight only when the centre actually shows the phone library:
    // `music_filter == All` alone left this row lit in Local/Wizard/
    // Playlists views, so clicking Local -> Songs looked like no-op.
    if nav_count_row(ui, Some(Icon::Music), false, "Songs", &tracks.to_string(), app.music_view == MusicView::Library && app.music_filter == MusicFilter::All, has_catalog) {
        pick(app, MusicFilter::All);
    }
    if nav_count_row(ui, Some(Icon::Grid), false, "Albums", &albums.to_string(), app.music_view == MusicView::PhoneAlbums, has_catalog) {
        app.music_view = MusicView::PhoneAlbums;
    }
    if nav_count_row(ui, Some(Icon::Contacts), false, "Artists", &artists.to_string(), app.music_view == MusicView::PhoneArtists, has_catalog) {
        app.music_view = MusicView::PhoneArtists;
    }
    if nav_count_row(ui, Some(Icon::Clock), false, "Recently played", &recent.to_string(), app.music_filter == MusicFilter::RecentlyPlayed && app.music_view == MusicView::Library, has_catalog) {
        pick(app, MusicFilter::RecentlyPlayed);
    }
    if nav_count_row(ui, Some(Icon::Star), false, "Top rated", &top.to_string(), app.music_filter == MusicFilter::TopRated && app.music_view == MusicView::Library, has_catalog) {
        pick(app, MusicFilter::TopRated);
    }
    // Phone playlists pulled from the device library, under their
    // library. Collapsed by default (sidebar space), and same-name
    // playlists are omitted here — their local counterpart above
    // already represents them after a sync.
    let phone: Vec<(usize, String, usize)> = app
        .catalog
        .as_ref()
        .map(|c| {
            let local_names: Vec<String> = app
                .settings
                .playlists
                .iter()
                .map(|pl| pl.name.trim().to_lowercase())
                .collect();
            c.playlists
                .iter()
                .enumerate()
                .filter(|(_, pl)| {
                    !local_names.contains(&pl.name.trim().to_lowercase())
                })
                .map(|(i, pl)| (i, pl.name.clone(), pl.sync_ids.len()))
                .collect()
        })
        .unwrap_or_default();
    if !phone.is_empty() {
        ui.add_space(8.0);
        if group_heading(
            ui,
            "Playlists",
            !app.settings.collapsed_phone_playlists,
            Icon::List,
        ) {
            app.settings.collapsed_phone_playlists =
                !app.settings.collapsed_phone_playlists;
            let _ = app.settings.save();
        }
        if !app.settings.collapsed_phone_playlists {
            for (i, name, n) in &phone {
                let active = app.music_view == MusicView::Playlists
                    && app.selected_phone_playlist == Some(*i);
                if nav_count_row(ui, Some(Icon::List), false, name, &n.to_string(), active, has_catalog) {
                    app.music_view = MusicView::Playlists;
                    app.selected_phone_playlist = Some(*i);
                    app.selected_playlist = None;
                }
            }
        }
    }
    }

    // --- Local library (under the device library) ---
    ui.add_space(14.0);
    let local_heading = match local {
        Some((_, _, _, _, b, _, _)) => format!("Local Library ({})", theme::fmt_bytes(b)),
        None => "Local Library".to_string(),
    };
    if group_heading(ui, &local_heading, !app.settings.collapsed_local, Icon::Laptop) {
        app.settings.collapsed_local = !app.settings.collapsed_local;
        let _ = app.settings.save();
    }
    if !app.settings.collapsed_local {
    match local {
        Some((files, _matched, _computer_only, _phone_only, _local_bytes, local_albums, local_artists)) => {
            let local_active = app.music_view == MusicView::Local;
            if nav_count_row(ui, Some(Icon::Music), false, "Songs", &files.to_string(), local_active && app.local_sort == 0 && !app.local_computer_only, true) {
                app.music_view = MusicView::Local;
                app.local_sort = 0;
                app.local_computer_only = false;
            }
            if nav_count_row(ui, Some(Icon::Grid), false, "Albums", &local_albums.to_string(), local_active && app.local_sort == 2 && !app.local_computer_only, true) {
                app.music_view = MusicView::Local;
                app.local_sort = 2;
                app.local_computer_only = false;
            }
            if nav_count_row(ui, Some(Icon::Contacts), false, "Artists", &local_artists.to_string(), local_active && app.local_sort == 1 && !app.local_computer_only, true) {
                app.music_view = MusicView::Local;
                app.local_sort = 1;
                app.local_computer_only = false;
            }
        }
        None => {
            theme::meta(ui, "Not set — Settings -> Music.");
        }
    }
    // Local playlists live under their library.
    ui.add_space(8.0);
    theme::meta(ui, "Playlists");
    let all_active = app.music_view == MusicView::Playlists
        && app.selected_playlist.is_none()
        && app.selected_phone_playlist.is_none();
    if nav_count_row(ui, Some(Icon::List), false, "All playlists", "", all_active, true) {
        app.music_view = MusicView::Playlists;
        app.selected_playlist = None;
        app.selected_phone_playlist = None;
    }
    let mine: Vec<(String, usize)> = app
        .settings
        .playlists
        .iter()
        .map(|pl| (pl.name.clone(), pl.paths.len()))
        .collect();
    if mine.is_empty() {
        if nav_count_row(ui, Some(Icon::List), false, "+ New playlist", "", app.music_view == MusicView::Playlists, true) {
            app.music_view = MusicView::Playlists;
            app.selected_playlist = None;
            app.selected_phone_playlist = None;
        }
    } else {
        for (i, (name, n)) in mine.iter().enumerate() {
            if playlist_drop_row(app, ui, i, name, *n) {
                app.music_view = MusicView::Playlists;
                app.selected_playlist = Some(i);
                app.selected_phone_playlist = None;
            }
        }
    }
    }


    // --- Sync ---
    ui.add_space(14.0);
    theme::section_label(ui, "Sync");
    let wiz_active = app.music_view == crate::gui::MusicView::Wizard;
    if theme::rail_button_icon_accent(ui, Icon::Spark, "Sync wizard", true) {
        if wiz_active {
            app.music_view = crate::gui::MusicView::Library;
            app.wizard_step = 1;
        } else {
            crate::gui::sections::music::wizard::open(app);
        }
    }
}

/// Quiet group heading with the library size baked in, e.g.
/// "iPhone Library (1.0 GB)" — no extra explanatory wording.
/// Clickable group heading with size baked in, e.g.
/// "iPhone Library (1.0 GB)" — chevron toggles the group; returns true
/// when clicked (caller flips + persists the collapsed flag).
fn group_heading(ui: &mut Ui, text: &str, expanded: bool, icon: Icon) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let c = rect.left_center() + Vec2::new(7.0, 0.0);
        let pts = if expanded {
            vec![
                Pos2::new(c.x - 4.0, c.y - 2.0),
                Pos2::new(c.x + 4.0, c.y - 2.0),
                Pos2::new(c.x, c.y + 3.0),
            ]
        } else {
            vec![
                Pos2::new(c.x - 2.0, c.y - 4.0),
                Pos2::new(c.x - 2.0, c.y + 4.0),
                Pos2::new(c.x + 3.5, c.y),
            ]
        };
        ui.painter()
            .add(Shape::convex_polygon(pts, theme::TEXT_FAINT, Stroke::NONE));
        crate::gui::icons::paint(
            ui.painter(),
            Rect::from_center_size(
                rect.left_center() + Vec2::new(24.0, 0.0),
                Vec2::splat(15.0),
            ),
            icon,
            theme::TEXT_FAINT,
        );
        ui.painter().text(
            rect.left_center() + Vec2::new(38.0, 0.0),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(11.0),
            theme::TEXT_FAINT,
        );
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// Sidebar playlist row: click opens it; dropping dragged song(s) onto
/// it adds them. Highlights while a drag hovers it.
fn playlist_drop_row(app: &mut FilesApp, ui: &mut Ui, idx: usize, name: &str, count: usize) -> bool {
    if let Some((_, t)) = app.playlist_drop_flash {
        if t.elapsed() >= std::time::Duration::from_millis(1200) {
            app.playlist_drop_flash = None;
        }
    }
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::click());
    let dragging = app.drag_payload.is_some();
    let active = app.music_view == MusicView::Playlists && app.selected_playlist == Some(idx);
    if ui.is_rect_visible(rect) {
        let flash = app
            .playlist_drop_flash
            .map(|(fi, t)| {
                fi == idx && t.elapsed() < std::time::Duration::from_millis(1200)
            })
            .unwrap_or(false);
        let bg = if flash {
            Some(theme::ACCENT.gamma_multiply(0.55))
        } else if dragging && resp.hovered() {
            Some(theme::ACCENT.gamma_multiply(0.35))
        } else if active {
            Some(theme::PILL_BORDER_HOVER.gamma_multiply(0.35))
        } else if resp.hovered() {
            Some(theme::ROW_HOVER)
        } else {
            None
        };
        if let Some(bg) = bg {
            ui.painter()
                .rect_filled(rect, egui::Rounding::same(6.0), bg);
        }
        if flash || (dragging && resp.hovered()) {
            ui.painter().rect_stroke(
                rect,
                egui::Rounding::same(6.0),
                egui::Stroke::new(1.5, theme::ACCENT),
            );
        }
        let icon_color = if dragging && resp.hovered() {
            theme::ACCENT_HI
        } else if active {
            theme::ACCENT_HI
        } else {
            theme::TEXT_DIM
        };
        crate::gui::icons::paint(
            ui.painter(),
            Rect::from_center_size(
                rect.left_center() + Vec2::new(18.0, 0.0),
                Vec2::splat(15.0),
            ),
            Icon::List,
            icon_color,
        );
        ui.painter().text(
            rect.left_center() + Vec2::new(34.0, 0.0),
            Align2::LEFT_CENTER,
            theme::clip(name, 18),
            FontId::proportional(13.0),
            if active { theme::TEXT } else { theme::TEXT_BODY },
        );
        ui.painter().text(
            rect.right_center() + Vec2::new(-10.0, 0.0),
            Align2::RIGHT_CENTER,
            format!("({count})"),
            FontId::proportional(11.0),
            theme::TEXT_FAINT,
        );
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if dragging && resp.hovered() && ui.input(|i| i.pointer.any_released()) {
        if let Some(paths) = app.drag_payload.take() {
            app.add_files_to_playlist(idx, &paths);
            app.playlist_drop_flash = Some((idx, std::time::Instant::now()));
        }
    }
    resp.clicked()
}

/// Rail row with a right-aligned count (prototype library rows).
/// Returns true when clicked (and enabled).
fn nav_count_row(ui: &mut Ui, icon: Option<Icon>, indent: bool, label: &str, count: &str, active: bool, enabled: bool) -> bool {
    nav_count_row_rect(ui, icon, indent, label, count, active, enabled).0
}

/// Like `nav_count_row` but also returns the allocated row rect
/// (screen coordinates, correct under rail scrolling) — used for
/// album drop targets.
fn nav_count_row_rect(ui: &mut Ui, icon: Option<Icon>, indent: bool, label: &str, count: &str, active: bool, enabled: bool) -> (bool, Rect) {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let bg = if active {
            Some(theme::PILL_BORDER_HOVER.gamma_multiply(0.35))
        } else if resp.hovered() && enabled {
            Some(theme::ROW_HOVER)
        } else {
            None
        };
        if let Some(bg) = bg {
            ui.painter()
                .rect_filled(rect, egui::Rounding::same(6.0), bg);
        }
        let fg = if !enabled {
            theme::TEXT_FAINT
        } else if active {
            theme::TEXT
        } else {
            theme::TEXT_BODY
        };
        let base = if indent { 14.0 } else { 0.0 };
        if let Some(ic) = icon {
            let icon_color = if !enabled {
                theme::TEXT_FAINT
            } else if active {
                theme::ACCENT_HI
            } else {
                theme::TEXT_DIM
            };
            crate::gui::icons::paint(
                ui.painter(),
                Rect::from_center_size(
                    rect.left_center() + Vec2::new(18.0 + base, 0.0),
                    Vec2::splat(15.0),
                ),
                ic,
                icon_color,
            );
        }
        ui.painter().text(
            rect.left_center() + Vec2::new(34.0 + base, 0.0),
            Align2::LEFT_CENTER,
            theme::clip(label, 18),
            FontId::proportional(13.0),
            fg,
        );
        ui.painter().text(
            rect.right_center() + Vec2::new(-10.0, 0.0),
            Align2::RIGHT_CENTER,
            if count.is_empty() {
                String::new()
            } else {
                format!("({count})")
            },
            FontId::proportional(11.0),
            theme::TEXT_FAINT,
        );
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    (enabled && resp.clicked(), rect)
}

fn photos_nav(app: &mut FilesApp, ui: &mut Ui) {
    crate::gui::sections::photos_local::ensure_local_photos(app);
    app.photo_album_row_rects.clear();
    if let Some((_, t)) = app.photo_drop_flash {
        if t.elapsed() >= std::time::Duration::from_millis(1200) {
            app.photo_drop_flash = None;
        }
    }

    // --- Phone Library (DCIM buckets on the device) ---
    if group_heading(ui, "Phone Library", !app.settings.collapsed_photos_phone, Icon::Phone) {
        app.settings.collapsed_photos_phone = !app.settings.collapsed_photos_phone;
        let _ = app.settings.save();
    }
    if !app.settings.collapsed_photos_phone {
        // Just the merged content: DCIM buckets (100APPLE, ...) are
        // storage plumbing, not user organisation — the Photos app
        // never shows them either.
        let all_count = if app.photo_path == crate::gui::PHOTOS_ALL {
            app.photos.iter().filter(|e| !e.is_dir).count().to_string()
        } else {
            String::new()
        };
        if nav_count_row(
            ui,
            Some(Icon::Photos),
            false,
            "Library",
            &all_count,
            !app.photo_local && app.photo_path == crate::gui::PHOTOS_ALL,
            true,
        ) {
            app.nav_photos(crate::gui::PHOTOS_ALL.to_string());
        }
    }

    // --- Local Library (Settings -> Photos directory) ---
    ui.add_space(14.0);
    if group_heading(ui, "Local Library", !app.settings.collapsed_photos_local, Icon::Laptop) {
        app.settings.collapsed_photos_local = !app.settings.collapsed_photos_local;
        let _ = app.settings.save();
    }
    if !app.settings.collapsed_photos_local {
        if app.settings.photos_dir.as_os_str().is_empty() {
            theme::meta(ui, "Not set — Settings -> Photos.");
        } else {
            let (total, stills, videos, _) =
                crate::gui::sections::photos_local::unique_media_counts(&app.local_photos);
            if nav_count_row(
                ui,
                Some(Icon::Photos),
                false,
                "All media",
                &total.to_string(),
                app.photo_local && app.photo_kind == 0,
                true,
            ) {
                app.photo_local = true;
                app.photo_local_viewer = None;
                app.photo_kind = 0;
            }
            // Kind rows: stills + videos == all (unique files, see
            // unique_media_counts), so the grid matches the global
            // counts shown here.
            if nav_count_row(
                ui,
                Some(Icon::Photos),
                false,
                "Photos",
                &stills.to_string(),
                app.photo_local && app.photo_kind == 1,
                true,
            ) {
                app.photo_local = true;
                app.photo_local_viewer = None;
                app.photo_kind = 1;
            }
            if nav_count_row(
                ui,
                Some(Icon::Play),
                false,
                "Videos",
                &videos.to_string(),
                app.photo_local && app.photo_kind == 2,
                true,
            ) {
                app.photo_local = true;
                app.photo_kind = 2;
                app.photo_local_viewer = None;
            }
        }
    }

    // --- Sync ---
    ui.add_space(14.0);
    theme::section_label(ui, "Sync");
    let wiz_active = app.photo_wizard_step > 0;
    if theme::rail_button_icon_accent(ui, Icon::Spark, "Sync wizard", true) {
        if wiz_active {
            app.photo_wizard_step = 0;
        } else {
            crate::gui::sections::photos_wizard::open(app);
        }
    }
    if wiz_active {
        theme::meta(ui, "Wizard open — click again to close.");
    }

    // --- Playlists (phone albums from Photos.sqlite) ---
    ui.add_space(14.0);
    if group_heading(ui, "Photo Albums", !app.settings.collapsed_photos_playlists, Icon::List) {
        app.settings.collapsed_photos_playlists = !app.settings.collapsed_photos_playlists;
        let _ = app.settings.save();
    }
    if !app.settings.collapsed_photos_playlists {
        if !app.photo_albums.is_empty() {
            let albums = app.photo_albums.clone();
            for album in &albums {
                let active = app.photo_album_filter == Some(album.id);
                let (row_clicked, row_rect) = nav_count_row_rect(
                    ui,
                    Some(Icon::Grid),
                    false,
                    &album.title,
                    &album.count.to_string(),
                    active,
                    true,
                );
                if row_clicked {
                    app.photo_album_filter = Some(album.id);
                    if app.photo_path != crate::gui::PHOTOS_ALL {
                        app.nav_photos(crate::gui::PHOTOS_ALL.to_string());
                    } else {
                        app.photo_local = false;
                    }
                }
                app.photo_album_row_rects.push((album.id, row_rect));
                // Light up the album being dragged over; flash it
                // briefly after a successful drop.
                let dragging =
                    app.photo_drag_phone.is_some() || app.photo_drag_local_files.is_some();
                let hovered = dragging
                    && ui
                        .input(|i| i.pointer.interact_pos())
                        .map(|pos| row_rect.contains(pos))
                        .unwrap_or(false);
                let flash = app
                    .photo_drop_flash
                    .map(|(fid, t)| fid == album.id && t.elapsed() < std::time::Duration::from_millis(1200))
                    .unwrap_or(false);
                if hovered || flash {
                    let alpha = if flash { 0.55 } else { 0.35 };
                    ui.painter().rect_filled(
                        row_rect,
                        egui::Rounding::same(6.0),
                        theme::ACCENT.gamma_multiply(alpha),
                    );
                    ui.painter().rect_stroke(
                        row_rect,
                        egui::Rounding::same(6.0),
                        egui::Stroke::new(1.5, theme::ACCENT),
                    );
                }
            }
        }
        // Drop target: a drag released over an album row links
        // (phone photos) or pushes+links (local files) into it.
        {
            let drag_phone = app.photo_drag_phone.clone();
            let drag_local = app.photo_drag_local_files.clone();
            if (drag_phone.is_some() || drag_local.is_some())
                && ui.input(|i| i.pointer.any_released())
            {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    if let Some((album_id, _)) = app
                        .photo_album_row_rects
                        .iter()
                        .find(|(_, r)| r.contains(pos))
                        .map(|(id, r)| (*id, *r))
                    {
                        let state = crate::gui::settings::effective_state_dir(&app.settings);
                        if let Some(paths) = &drag_phone {
                            app.photo_op_start("Linking photos into album…");
                            app.send_cmd(crate::gui::worker::Cmd::PhotoAlbumMutate {
                                state,
                                mutation: crate::photosync::AlbumMutation::Add(
                                    album_id,
                                    paths.clone(),
                                ),
                            });
                            app.status =
                                format!("linking {} photo(s) into album…", paths.len());
                        } else if let Some(files) = &drag_local {
                            app.photo_op_start("Pushing photos into album…");
                            app.send_cmd(crate::gui::worker::Cmd::PhotoPushAlbum {
                                state,
                                files: files.clone(),
                                target: crate::photosync::AlbumTarget::Existing(album_id),
                            });
                            app.status = "pushing photos into album…".into();
                        }
                        app.photo_drop_flash =
                            Some((album_id, std::time::Instant::now()));
                    }
                }
                app.photo_drag_phone = None;
                app.photo_drag_local_files = None;
            }
        }
        // New phone album: a full-width rail row (like Music's
        // "+ New playlist") that expands into an inline editor.
        if app.photo_new_album_editing {
            let resp = ui.add(
                egui::TextEdit::singleline(&mut app.photo_new_album)
                    .hint_text("Album name")
                    .desired_width(ui.available_width()),
            );
            resp.request_focus();
            let enter = resp.lost_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let name_ok = !app.photo_new_album.trim().is_empty();
            ui.horizontal(|ui| {
                if ui.add_enabled(name_ok, egui::Button::new("Create")).clicked()
                    || (enter && name_ok)
                {
                    let name = app.photo_new_album.trim().to_string();
                    app.photo_op_start("Creating album…");
                    let state = crate::gui::settings::effective_state_dir(&app.settings);
                    app.send_cmd(crate::gui::worker::Cmd::PhotoAlbumMutate {
                        state,
                        mutation: crate::photosync::AlbumMutation::Create(name),
                    });
                    app.photo_new_album.clear();
                    app.photo_new_album_editing = false;
                    app.status = "creating album…".into();
                }
                if ui.button("Cancel").clicked() {
                    app.photo_new_album_editing = false;
                    app.photo_new_album.clear();
                }
            });
        } else if nav_count_row(
            ui,
            Some(Icon::List),
            false,
            "+ New album",
            "",
            false,
            true,
        ) {
            app.photo_new_album_editing = true;
        }
    }

    ui.add_space(16.0);
    theme::section_label(ui, "Import folder");
    theme::meta(ui, &theme::clip(&app.photo_export_dir.to_string_lossy(), 30));
}

/// Contacts rail: search + count + new, then the clickable names
/// list (iPhoneMagic layout) — the selected contact's form fills the
/// centre pane. Rows are snapshots; clicking sets the selection the
/// centre form reads.
fn contacts_nav(app: &mut FilesApp, ui: &mut Ui) {
    crate::gui::sections::contacts::ensure_contacts_loaded(app);

    // Collapsible address-book list (like the Music/Photos groups).
    let heading = format!("Address Book ({})", app.contacts.len());
    if group_heading(ui, &heading, !app.settings.collapsed_contacts_book, Icon::Contacts) {
        app.settings.collapsed_contacts_book = !app.settings.collapsed_contacts_book;
        let _ = app.settings.save();
    }
    if !app.settings.collapsed_contacts_book {
        ui.horizontal(|ui| {
            theme::meta(ui, &format!("{} contacts", app.contacts.len()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("+ New").clicked() {
                    crate::gui::sections::contacts::create_contact(app);
                }
            });
        });
        ui.add_space(6.0);
        ui.add(
            TextEdit::singleline(&mut app.contact_search)
                .hint_text("Search contacts…")
                .desired_width(f32::INFINITY),
        );
        ui.add_space(10.0);

        let rows = crate::gui::sections::contacts::filtered_contact_rows(app);
        if rows.is_empty() {
            if app.contacts.is_empty() {
                theme::meta(ui, "No contacts yet — Refresh from Thunderbird or iPhone in the main pane.");
            } else {
                theme::meta(ui, "No contacts match that search.");
            }
        } else {
            let mut clicked: Option<u64> = None;
            for (id, label) in &rows {
                let active = app.selected_contact == Some(*id);
                if nav_count_row(ui, Some(Icon::Contacts), false, label, "", active, true) {
                    clicked = Some(*id);
                }
            }
            if let Some(id) = clicked {
                app.selected_contact = Some(id);
                // Show the contact form in the main pane (exit the
                // sync wizard if it was open over it).
                crate::gui::sections::contacts_wizard::exit(app);
            }
        }
    }

}

/// Sync section pinned at the bottom of the rail (above the Settings
/// footer), like the Music/Photos Sync sections — but outside the
/// nav scroll area, because the contacts list itself can be
/// hundreds of rows long and would push it out of sight.
pub(crate) fn contacts_sync_section(app: &mut FilesApp, ui: &mut Ui) {
    ui.add_space(10.0);
    theme::section_label(ui, "Sync");
    let wiz_active = app.contacts_wizard_step > 0;
    if theme::rail_button_icon_accent(ui, Icon::Spark, "Sync wizard", true) {
        if wiz_active {
            crate::gui::sections::contacts_wizard::exit(app);
        } else {
            crate::gui::sections::contacts_wizard::open(app);
        }
    }
    if wiz_active {
        theme::meta(ui, "Wizard open — click again to close.");
    }
}

fn files_nav(app: &mut FilesApp, ui: &mut Ui) {
    theme::section_label(ui, "Quick paths");
    for &(path, friendly) in SHORTCUTS.iter() {
        let active = app.current_path == path;
        if theme::rail_button(ui, friendly, active, true) {
            app.action_ls(path.to_string());
        }
    }
    ui.add_space(14.0);
    theme::section_label(ui, "Current path");
    ui.add(
        TextEdit::singleline(&mut app.current_path)
            .font(FontId::monospace(11.0))
            .desired_width(f32::INFINITY),
    );
    if ui
        .add_sized([ui.available_width(), 26.0], Button::new("Go"))
        .clicked()
    {
        let p = app.current_path.clone();
        app.action_ls(p);
    }
}

