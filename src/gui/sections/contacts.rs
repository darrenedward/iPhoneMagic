//! # Contacts section
//!
//! Layout mirrors iPhoneMagic: the contact names list lives in the
//! left rail (`rail::contacts_nav` — search, count, + new, clickable
//! rows), and the selected contact's well-formed form fills the main
//! pane (Identity / Phone / Email / Notes sections, repeating entry
//! rows, preserved extra fields).
//!
//! The workspace is the editable third node of the 3-way model: the
//! selected desktop address book (Thunderbird, read-only) merges in
//! via *Refresh from Thunderbird*, the iPhone merges in/out via live
//! MobileSync (`crate::mobilesync`). Writes to the phone (push /
//! delete) are confirmed and never inferred from a missing record.

use eframe::egui::{self, Align, Align2, Layout, Margin, RichText, Rounding, Stroke, Ui};

use super::super::theme;
use super::super::worker::Cmd;
use super::super::FilesApp;
use crate::contacts::Contact;
use crate::gui::settings::{effective_state_dir, ContactsSource};

/// Load the workspace once per run (rail and centre both call this).
pub(crate) fn ensure_contacts_loaded(app: &mut FilesApp) {
    if app.contacts_loaded {
        return;
    }
    let state = effective_state_dir(&app.settings);
    match crate::contacts::load_workspace(&state) {
        Ok(list) => app.contacts = list,
        Err(e) => app.status = format!("contacts workspace: {e:#}"),
    }
    app.contacts_loaded = true;
}

pub(crate) fn persist_workspace(app: &mut FilesApp, state: &std::path::Path) {
    persist(app, state);
}

fn persist(app: &mut FilesApp, state: &std::path::Path) {
    match crate::contacts::save_workspace(state, &app.contacts) {
        Ok(()) => app.status = "contacts saved".into(),
        Err(e) => app.status = format!("save contacts failed: {e:#}"),
    }
}

/// Append a blank contact, persist, and select it. Used by the rail
/// list's + button.
pub(crate) fn create_contact(app: &mut FilesApp) {
    let state = effective_state_dir(&app.settings);
    let id = app.contacts.iter().map(|c| c.id).max().unwrap_or(0) + 1;
    app.contacts.push(Contact { id, ..Default::default() });
    app.selected_contact = Some(id);
    app.contacts_dirty = false;
    // Selecting/creating a contact shows its form in the main pane,
    // even if the sync wizard was open.
    app.contacts_wizard_step = 0;
    persist(app, &state);
}

/// (id, display name) rows matching the rail search, name-sorted.
pub(crate) fn filtered_contact_rows(app: &FilesApp) -> Vec<(u64, String)> {
    let q = app.contact_search.trim().to_ascii_lowercase();
    let mut rows: Vec<(u64, String)> = app
        .contacts
        .iter()
        .filter(|c| {
            q.is_empty()
                || c.display_name.to_ascii_lowercase().contains(&q)
                || c.organization.to_ascii_lowercase().contains(&q)
                || c.emails.iter().any(|e| e.value.to_ascii_lowercase().contains(&q))
                || c.phones.iter().any(|p| p.value.to_ascii_lowercase().contains(&q))
        })
        .map(|c| {
            let label = if c.display_name.trim().is_empty() {
                "(no name)".to_string()
            } else {
                c.display_name.clone()
            };
            (c.id, label)
        })
        .collect();
    rows.sort_by(|a, b| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()));
    rows
}

fn text_field(ui: &mut Ui, label: &str, value: &mut String) -> bool {
    ui.label(RichText::new(label).size(12.0).color(theme::TEXT_DIM));
    let changed = ui.text_edit_singleline(value).changed();
    ui.add_space(6.0);
    changed
}

/// iPhoneMagic-style section card: title left, optional add button
/// right, body below.
fn card(
    ui: &mut Ui,
    title: &str,
    add_label: Option<&str>,
    add_clicked: &mut bool,
    body: impl FnOnce(&mut Ui),
) {
    egui::Frame::none()
        .fill(theme::RAIL_BG)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::symmetric(14.0, 10.0))
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).strong().size(13.0).color(theme::TEXT_BODY));
                if let Some(label) = add_label {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(label).clicked() {
                            *add_clicked = true;
                        }
                    });
                }
            });
            ui.add_space(6.0);
            body(ui);
        });
    ui.add_space(10.0);
}

/// Labelled single-line field at a fixed width (Identity grid).
fn grid_field(ui: &mut Ui, label: &str, value: &mut String, width: f32) -> bool {
    let mut changed = false;
    ui.vertical(|ui| {
        ui.label(RichText::new(label).size(12.0).color(theme::TEXT_DIM));
        changed = ui.add(egui::TextEdit::singleline(value).desired_width(width)).changed();
    });
    changed
}

/// Identity-grid field bound to a preserved scalar (middle name,
/// job title, …): edits write back into `extra_scalars`, empty
/// values remove the key.
fn extra_grid_field(
    contact: &mut Contact,
    ui: &mut Ui,
    key: &str,
    label: &str,
    width: f32,
) -> bool {
    let mut v = contact.extra_scalars.get(key).cloned().unwrap_or_default();
    let changed = grid_field(ui, label, &mut v, width);
    if changed {
        if v.is_empty() {
            contact.extra_scalars.remove(key);
        } else {
            contact.extra_scalars.insert(key.to_string(), v);
        }
    }
    changed
}

const PHONE_LABEL_OPTS: [&str; 9] = [
    "Mobile", "iPhone", "Home", "Work", "Main", "Home Fax", "Work Fax", "Pager", "Other",
];
const EMAIL_LABEL_OPTS: [&str; 4] = ["Home", "Work", "iCloud", "Other"];

/// Repeating labelled rows (phones/emails): label dropdown + value
/// + Remove. The dropdown displays the entry's existing label
/// untouched — device/custom labels the iPhone user set are kept
/// verbatim unless the user actively picks a different one.
/// Returns true if anything changed.
fn labelled_rows(
    ui: &mut Ui,
    id_prefix: &str,
    label_opts: &[&str],
    entries: &mut Vec<crate::contacts::ContactEntry>,
    empty_text: &str,
) -> bool {
    let mut edited = false;
    if entries.is_empty() {
        theme::meta(ui, empty_text);
        return false;
    }
    let mut remove: Option<usize> = None;
    for i in 0..entries.len() {
        ui.horizontal(|ui| {
            let before = entries[i].label.clone();
            egui::ComboBox::from_id_source(format!("contact_label_{id_prefix}_{i}"))
                .selected_text(entries[i].label.clone())
                .width(104.0)
                .show_ui(ui, |ui| {
                    ui.set_min_width(104.0);
                    for opt in label_opts {
                        ui.selectable_value(&mut entries[i].label, opt.to_string(), *opt);
                    }
                });
            if entries[i].label != before {
                edited = true;
            }
            let vw = (ui.available_width() - 76.0).max(160.0);
            if ui
                .add(egui::TextEdit::singleline(&mut entries[i].value).desired_width(vw))
                .changed()
            {
                edited = true;
            }
            if ui.button("Remove").clicked() {
                remove = Some(i);
            }
        });
        ui.add_space(2.0);
    }
    if let Some(i) = remove {
        entries.remove(i);
        edited = true;
    }
    edited
}

/// Repeating plain rows (addresses/urls): value + Remove.
fn plain_rows(ui: &mut Ui, values: &mut Vec<String>, empty_text: &str) -> bool {
    let mut edited = false;
    if values.is_empty() {
        theme::meta(ui, empty_text);
        return false;
    }
    let mut remove: Option<usize> = None;
    for i in 0..values.len() {
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 76.0).max(160.0);
            if ui
                .add(egui::TextEdit::singleline(&mut values[i]).desired_width(w))
                .changed()
            {
                edited = true;
            }
            if ui.button("Remove").clicked() {
                remove = Some(i);
            }
        });
        ui.add_space(2.0);
    }
    if let Some(i) = remove {
        values.remove(i);
        edited = true;
    }
    edited
}

/// Scalar keys surfaced as named Identity fields (already in
/// `extra_scalars` on records read from the phone / vCards).
const IDENTITY_EXTRA_KEYS: [&str; 10] = [
    "prefix",
    "middle name",
    "suffix",
    "nickname",
    "department",
    "job title",
    "birthday",
    "phonetic first name",
    "phonetic middle name",
    "phonetic last name",
];

/// Thunderbird-running prompt: shown when a sync-to-Thunderbird was
/// requested while Thunderbird holds its book locked. The user
/// closes Thunderbird, then confirms here; sync proceeds only once
/// detection says it's actually gone.
fn render_tb_blocked_modal(
    app: &mut FilesApp,
    ui: &mut Ui,
    state: &std::path::Path,
    tb_book: &Option<std::path::PathBuf>,
) {
    if !app.contacts_tb_blocked {
        return;
    }
    let (mut sync_now, mut cancel) = (false, false);
    egui::Window::new("Thunderbird is open")
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ui.ctx(), |ui| {
            ui.label("Thunderbird locks its address book while it's running, so the sync can't write to it yet.");
            ui.label("Close Thunderbird, then sync — the book is backed up first and nothing is deleted.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("I've closed it — sync now").clicked() {
                    sync_now = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });
    if cancel {
        app.contacts_tb_blocked = false;
        app.contacts_tb_armed = false;
        app.status = "sync to Thunderbird cancelled".into();
    }
    if sync_now {
        if crate::contacts::thunderbird_running() {
            app.status = "Thunderbird is still running — close it fully (check the taskbar), then try again.".into();
        } else {
            app.contacts_tb_blocked = false;
            app.contacts_tb_armed = false;
            persist(app, state);
            if let Some(book) = tb_book.clone() {
                app.send_cmd(Cmd::ContactsSyncToThunderbird { state: state.to_path_buf(), book });
                app.status = "syncing workspace to Thunderbird…".into();
            }
        }
    }
}

pub fn contacts_ui(app: &mut FilesApp, ui: &mut Ui) -> Option<Cmd> {
    ensure_contacts_loaded(app);
    let state = effective_state_dir(&app.settings);
    let tb_book = if matches!(app.settings.contacts_source, ContactsSource::Thunderbird) {
        crate::gui::settings::resolved_contacts_book(&app.settings)
    } else {
        None
    };
    let udid: Option<String> = app.device_card.as_ref().map(|c| c.udid.clone());

    if app.contacts_wizard_step > 0 {
        crate::gui::sections::contacts_wizard::wizard_ui(app, ui, &state, &tb_book);
        render_tb_blocked_modal(app, ui, &state, &tb_book);
        return None;
    }

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            theme::h1(ui, "Contacts");
            theme::meta(
                ui,
                &format!(
                    "{} in workspace · Thunderbird + iPhone <-> workspace",
                    app.contacts.len()
                ),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Export vCard…").clicked() {
                if app.contacts.is_empty() {
                    app.status = "nothing to export yet".into();
                } else if let Some(picked) = rfd::FileDialog::new()
                    .set_title("Export contacts as vCard")
                    .add_filter("vCard", &["vcf"])
                    .set_file_name("contacts.vcf")
                    .save_file()
                {
                    let text = crate::contacts::contacts_to_vcard(&app.contacts);
                    app.status = match std::fs::write(&picked, text) {
                        Ok(()) => format!("exported {} contacts to {}", app.contacts.len(), picked.display()),
                        Err(e) => format!("export failed: {e}"),
                    };
                }
            }
            let refresh_label = match &tb_book {
                Some(_) => "Refresh from Thunderbird",
                None => "Refresh from Thunderbird (no book selected)",
            };
            if ui.add_enabled(tb_book.is_some(), egui::Button::new(refresh_label)).clicked() {
                if let Some(book) = tb_book.clone() {
                    app.status = "importing from Thunderbird…".into();
                    app.send_cmd(Cmd::ContactsImportThunderbird { state: state.clone(), book, mode: app.settings.contacts_merge_mode });
                }
            }
            let tb_sync_label = if app.contacts_tb_armed {
                "Sync to Thunderbird — click again to confirm"
            } else {
                "Sync to Thunderbird"
            };
            if ui.add_enabled(tb_book.is_some(), egui::Button::new(tb_sync_label)).clicked() {
                if crate::contacts::thunderbird_running() {
                    // Thunderbird locks its book while running: prompt
                    // the user to close it, then sync from the modal.
                    app.contacts_tb_armed = false;
                    app.contacts_tb_blocked = true;
                    app.status = "Thunderbird is open — close it, then confirm the sync.".into();
                } else if app.contacts_tb_armed {
                    app.contacts_tb_armed = false;
                    persist(app, &state);
                    if let Some(book) = tb_book.clone() {
                        app.send_cmd(Cmd::ContactsSyncToThunderbird { state: state.clone(), book });
                        app.status = "syncing workspace to Thunderbird…".into();
                    }
                } else {
                    app.contacts_tb_armed = true;
                    app.status = "Sync to Thunderbird writes the workspace into the selected book (backup made first, nothing deleted; Thunderbird must be closed). Click again to confirm.".into();
                }
            }
            if ui.add_enabled(app.connected, egui::Button::new("Refresh from iPhone")).clicked() {
                app.contacts_push_armed = false;
                app.status = "reading iPhone contacts…".into();
                app.send_cmd(Cmd::ContactsImportPhone { state: state.clone(), udid: udid.clone(), mode: app.settings.contacts_merge_mode, cancel: None });
            }
            let push_label = if app.contacts_push_armed {
                "Push to iPhone — click again to confirm"
            } else {
                "Push to iPhone"
            };
            if ui
                .add_enabled(app.connected && !app.contacts.is_empty(), egui::Button::new(push_label))
                .clicked()
            {
                if app.contacts_push_armed {
                    app.contacts_push_armed = false;
                    persist(app, &state);
                    app.send_cmd(Cmd::ContactsPushPhone {
                        state: state.clone(),
                        contacts: app.contacts.clone(),
                        deleted: Vec::new(),
                        udid: udid.clone(), cancel: None,
                    });
                    app.status = "pushing workspace contacts to iPhone…".into();
                } else {
                    app.contacts_push_armed = true;
                    app.status = "Push sends workspace additions/updates to the iPhone (first use also enables tethered Contacts sync on the device). Click Push again to confirm.".into();
                }
            }
        });
    });

    ui.add_space(8.0);
    match &tb_book {
        Some(p) => theme::meta(ui, &format!("Source (read-only): {}", p.display())),
        None => theme::meta(
            ui,
            "No Thunderbird book selected — Settings → Contacts picks the actual address book.",
        ),
    }
    if tb_book.is_some() {
        theme::meta(
            ui,
            "Refresh from Thunderbird imports that book; Sync to Thunderbird writes the workspace back into it (backup first, Thunderbird must be closed).",
        );
    }
    ui.add_space(14.0);

    let index = app
        .selected_contact
        .and_then(|id| app.contacts.iter().position(|c| c.id == id));
    let Some(index) = index else {
        let on_phone = app.contacts.iter().filter(|c| c.device_id.is_some()).count();
        let from_book = app.contacts.iter().filter(|c| !c.source_uid.is_empty()).count();
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            theme::h1(ui, "No contact selected");
            ui.add_space(6.0);
            theme::meta(
                ui,
                &format!(
                    "{} in workspace · {} on iPhone · {} from a desktop book",
                    app.contacts.len(),
                    on_phone,
                    from_book
                ),
            );
            ui.add_space(6.0);
            theme::meta(ui, "Pick a name in the sidebar, or Refresh from Thunderbird / iPhone to import contacts.");
        });
        return None;
    };

    // --- Detail form (iPhoneMagic-style sections) ---
    let device_id: Option<i64> = app.contacts[index].device_id;
    let title = {
        let name = app.contacts[index].display_name.trim();
        if name.is_empty() { "Untitled contact" } else { name }
    }
    .to_string();
    let (mut save_clicked, mut sync_clicked, mut delete_clicked, mut delete_phone_clicked) =
        (false, false, false, false);
    let mut edited = false;
    egui::ScrollArea::vertical()
        .id_source("contact_form")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Fields stand out from the card background: brighter
            // text-edit fill (extreme_bg_color) + stronger border.
            {
                let v = ui.visuals_mut();
                v.extreme_bg_color = egui::Color32::from_rgb(0x26, 0x28, 0x33);
                v.widgets.inactive.bg_stroke = Stroke::new(1.0, theme::PILL_BORDER_HOVER);
            }
            ui.horizontal(|ui| {
                theme::h1(ui, &theme::clip(&title, 42));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add_enabled(app.connected, egui::Button::new("Sync to iPhone")).clicked() {
                        sync_clicked = true;
                    }
                    // Save is the form's primary action: pink accent
                    // button (shared wizard `primary`) when dirty,
                    // plain disabled button when nothing to save.
                    if app.contacts_dirty {
                        if crate::gui::sections::music::wizard::primary(ui, "Save contact", 140.0).clicked() {
                            save_clicked = true;
                        }
                    } else {
                        ui.add_enabled(false, egui::Button::new("Save contact"));
                    }
                });
            });
            let identity = match device_id {
                Some(dev) => format!("On iPhone (id {dev})"),
                None => "Not on iPhone yet".to_string(),
            };
            theme::meta(
                ui,
                &format!(
                    "{identity}{}{}",
                    if app.contacts_dirty { " · unsaved changes" } else { "" },
                    if app.contacts[index].source_uid.is_empty() {
                        String::new()
                    } else {
                        format!(" · source {}", app.contacts[index].source_uid)
                    }
                ),
            );
            ui.add_space(10.0);

            {
                let contact = &mut app.contacts[index];
                // Completeness at a glance (no need to scroll hunting).
                let mut missing: Vec<&str> = Vec::new();
                if contact.display_name.trim().is_empty()
                    && contact.first_name.trim().is_empty()
                    && contact.last_name.trim().is_empty()
                {
                    missing.push("name");
                }
                if contact.emails.is_empty() {
                    missing.push("email");
                }
                if contact.phones.is_empty() {
                    missing.push("phone");
                }
                if contact.addresses.is_empty() {
                    missing.push("address");
                }
                if missing.is_empty() {
                    theme::meta(ui, "All main fields present");
                } else {
                    ui.label(
                        RichText::new(format!("Missing fields: {}", missing.join(" · ")))
                            .size(12.0)
                            .color(theme::STAR),
                    );
                }
                ui.add_space(8.0);

                // Identity card: every name/part field visible at
                // once, empty ones included (iPhoneMagic layout).
                let mut name_changed = false;
                let mut dummy_add = false;
                card(ui, "Identity", None, &mut dummy_add, |ui| {
                    let w = ui.available_width();
                    let gap = 8.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        edited |= extra_grid_field(contact, ui, "prefix", "Prefix", (w - 3.0 * gap) * 0.14);
                        name_changed |= grid_field(ui, "First name", &mut contact.first_name, (w - 3.0 * gap) * 0.29);
                        edited |= extra_grid_field(contact, ui, "middle name", "Middle name", (w - 3.0 * gap) * 0.29);
                        name_changed |= grid_field(ui, "Last name", &mut contact.last_name, (w - 3.0 * gap) * 0.28);
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        let tw = (w - 2.0 * gap) / 3.0;
                        edited |= extra_grid_field(contact, ui, "suffix", "Suffix", tw);
                        edited |= extra_grid_field(contact, ui, "nickname", "Nickname", tw);
                        edited |= grid_field(ui, "Organization", &mut contact.organization, tw);
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        let tw = (w - 2.0 * gap) / 3.0;
                        edited |= extra_grid_field(contact, ui, "department", "Department", tw);
                        edited |= extra_grid_field(contact, ui, "job title", "Job title", tw);
                        edited |= extra_grid_field(contact, ui, "birthday", "Birthday", tw);
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        let tw = (w - 2.0 * gap) / 3.0;
                        edited |= extra_grid_field(contact, ui, "phonetic first name", "Phonetic first", tw);
                        edited |= extra_grid_field(contact, ui, "phonetic last name", "Phonetic last", tw);
                    });
                });
                if name_changed {
                    edited = true;
                    contact.display_name =
                        format!("{} {}", contact.first_name, contact.last_name).trim().to_string();
                }

                let mut add_phone = false;
                card(ui, "Phone", Some("+ Add phone"), &mut add_phone, |ui| {
                    edited |= labelled_rows(ui, "phone", &PHONE_LABEL_OPTS, &mut contact.phones, "No phone fields.");
                });
                if add_phone {
                    contact.phones.push(crate::contacts::ContactEntry::new(""));
                    edited = true;
                }

                let mut add_email = false;
                card(ui, "Email", Some("+ Add email"), &mut add_email, |ui| {
                    edited |= labelled_rows(ui, "email", &EMAIL_LABEL_OPTS, &mut contact.emails, "No email fields.");
                });
                if add_email {
                    contact.emails.push(crate::contacts::ContactEntry::new(""));
                    edited = true;
                }

                let mut add_address = false;
                card(ui, "Address", Some("+ Add address"), &mut add_address, |ui| {
                    edited |= plain_rows(ui, &mut contact.addresses, "No address fields.");
                });
                if add_address {
                    contact.addresses.push(String::new());
                    edited = true;
                }

                let mut add_url = false;
                card(ui, "URL", Some("+ Add url"), &mut add_url, |ui| {
                    edited |= plain_rows(ui, &mut contact.urls, "No url fields.");
                });
                if add_url {
                    contact.urls.push(String::new());
                    edited = true;
                }

                let mut dummy_note_add = false;
                card(ui, "Notes", None, &mut dummy_note_add, |ui| {
                    if ui.add(egui::TextEdit::multiline(&mut contact.note).desired_rows(3).desired_width(f32::INFINITY)).changed() {
                        edited = true;
                    }
                });

                // Any remaining preserved scalars, editable.
                let unknown_keys: Vec<String> = contact
                    .extra_scalars
                    .keys()
                    .filter(|k| !IDENTITY_EXTRA_KEYS.contains(&k.as_str()))
                    .cloned()
                    .collect();
                if !unknown_keys.is_empty() {
                    let mut dummy_x = false;
                    let mut unknown = unknown_keys;
                    unknown.sort();
                    card(ui, "Other fields", None, &mut dummy_x, |ui| {
                        for k in &unknown {
                            let mut v = contact.extra_scalars.get(k).cloned().unwrap_or_default();
                            if text_field(ui, k, &mut v) {
                                edited = true;
                                if v.is_empty() {
                                    contact.extra_scalars.remove(k);
                                } else {
                                    contact.extra_scalars.insert(k.clone(), v);
                                }
                            }
                        }
                    });
                }

                ui.horizontal(|ui| {
                    delete_clicked = ui.button("Delete from workspace").clicked();
                    if let Some(dev) = contact.device_id {
                        let label = if app.contacts_delete_armed == Some(dev) {
                            "Delete from iPhone — click again to confirm"
                        } else {
                            "Delete from iPhone too"
                        };
                        delete_phone_clicked = ui
                            .add_enabled(app.connected, egui::Button::new(label))
                            .clicked();
                    }
                });
            }
        });

    if edited {
        app.contacts_dirty = true;
        app.contacts_push_armed = false;
    }
    if save_clicked {
        persist(app, &state);
        app.contacts_dirty = false;
    }
    if sync_clicked {
        persist(app, &state);
        let snapshot = vec![app.contacts[index].clone()];
        app.send_cmd(Cmd::ContactsPushPhone {
            state: state.clone(),
            contacts: snapshot,
            deleted: Vec::new(),
            udid: udid.clone(), cancel: None,
        });
        app.status = "syncing contact to iPhone…".into();
    }
    if delete_phone_clicked {
        if let Some(dev) = device_id {
            if app.contacts_delete_armed == Some(dev) {
                app.contacts_delete_armed = None;
                let removed = app.contacts.remove(index);
                app.selected_contact = None;
                persist(app, &state);
                app.send_cmd(Cmd::ContactsPushPhone {
                    state: state.clone(),
                    contacts: app.contacts.clone(),
                    deleted: vec![dev],
                    udid: udid.clone(), cancel: None,
                });
                app.status = format!("deleting {} from iPhone…", removed.display_name);
            } else {
                app.contacts_delete_armed = Some(dev);
                app.status = "Delete from iPhone permanently removes this contact on the phone. Click it again to confirm.".into();
            }
        }
    }
    if delete_clicked {
        let removed = app.contacts.remove(index);
        app.selected_contact = None;
        app.contacts_dirty = false;
        persist(app, &state);
        app.status = format!(
            "removed {} from workspace (sources untouched; Refresh re-imports it)",
            removed.display_name
        );
    }

    render_tb_blocked_modal(app, ui, &state, &tb_book);

    None
}
