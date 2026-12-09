//! # Contacts source selection
//!
//! Which application owns the address book, and which exact book file to
//! read. Detection only — the contact reader itself is still Phase 4.

use eframe::egui::{self, RichText, Ui};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::Settings;
use crate::gui::theme;

/// Contacts address-book source (reference parity with iPhoneMagic; detection
/// not performed here — honest selection only).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
pub enum ContactsSource {
    #[default]
    None,
    Thunderbird,
    Mailcraft,
    Local,
    Custom(PathBuf),
}

pub fn contacts_source_picker(ui: &mut Ui, s: &mut Settings) {
    ui.label(RichText::new("Address-book source").size(12.0).color(theme::TEXT_DIM));
    let current = match &s.contacts_source {
        ContactsSource::None => "None".to_string(),
        ContactsSource::Thunderbird => "Thunderbird".into(),
        ContactsSource::Mailcraft => "Mailcraft".into(),
        ContactsSource::Local => "Local".into(),
        ContactsSource::Custom(p) => format!("Custom: {}", p.display()),
    };
    let mut pick: Option<ContactsSource> = None;
    egui::ComboBox::from_id_source("contacts_source")
        .selected_text(current)
        .show_ui(ui, |ui| {
            ui.set_min_width(ui.available_width().max(240.0));
            if ui.selectable_label(matches!(s.contacts_source, ContactsSource::None), "None").clicked() { pick = Some(ContactsSource::None); }
            if ui.selectable_label(matches!(s.contacts_source, ContactsSource::Thunderbird), "Thunderbird").clicked() { pick = Some(ContactsSource::Thunderbird); }
            if ui.selectable_label(matches!(s.contacts_source, ContactsSource::Mailcraft), "Mailcraft").clicked() { pick = Some(ContactsSource::Mailcraft); }
            if ui.selectable_label(matches!(s.contacts_source, ContactsSource::Local), "Local").clicked() { pick = Some(ContactsSource::Local); }
        });
    if let Some(p) = pick { s.contacts_source = p; }
    ui.add_space(6.0);

    // A source alone is not enough: Thunderbird can have several profiles,
    // and Mailcraft / Local may be an exported file. Let the user pick the
    // exact book (auto = first detected).
    if matches!(s.contacts_source, ContactsSource::None) {
        return;
    }
    ui.label(RichText::new("Address book").size(12.0).color(theme::TEXT_DIM));
    let books = detected_address_books(&s.contacts_source);
    ui.horizontal(|ui| {
        let selected = if s.contacts_book.as_os_str().is_empty() {
            if books.is_empty() {
                "Choose file…".to_string()
            } else {
                "Auto (first detected)".to_string()
            }
        } else {
            book_label(&s.contacts_book)
        };
        egui::ComboBox::from_id_source("contacts_book")
            .selected_text(selected)
            .show_ui(ui, |ui| {
                ui.set_min_width(ui.available_width().max(320.0));
                if ui
                    .selectable_label(
                        s.contacts_book.as_os_str().is_empty(),
                        "Auto (first detected)",
                    )
                    .clicked()
                {
                    s.contacts_book = PathBuf::new();
                }
                for book in &books {
                    if ui
                        .selectable_label(s.contacts_book == *book, book_label(book))
                        .clicked()
                    {
                        s.contacts_book = book.clone();
                    }
                }
            });
        if ui.button("Browse…").clicked() {
            let dialog = rfd::FileDialog::new()
                .set_title("Choose address book")
                .add_filter("Address books", &["sqlite", "mab", "vcf", "csv"]);
            if let Some(picked) = dialog.pick_file() {
                s.contacts_book = picked;
            }
        }
    });
    if !s.contacts_book.as_os_str().is_empty() {
        let count = match book_card_count(&s.contacts_book) {
            Some(1) => " · 1 contact".to_string(),
            Some(n) => format!(" · {n} contacts"),
            None => String::new(),
        };
        theme::meta(ui, &format!("Using {}{count}", s.contacts_book.display()));
    } else if books.is_empty() {
        theme::meta(
            ui,
            "No address book detected; choose a vCard/CSV/SQLite file.",
        );
    } else {
        theme::meta(ui, &format!("{} address book(s) detected.", books.len()));
    }
    // Mailcraft has no stable native contact file we may modify: detect
    // its data dir and steer the user to export-then-import (same
    // policy as iPhoneMagic). The exported file is picked via Browse.
    if matches!(s.contacts_source, ContactsSource::Mailcraft) {
        match mailcraft_root() {
            Some(root) => theme::meta(
                ui,
                &format!(
                    "Mailcraft detected at {}. Export contacts there as vCard/CSV, then Browse to the exported file.",
                    root.display()
                ),
            ),
            None => theme::meta(
                ui,
                "Mailcraft not detected (~/.config/mailcraft or XDG locations); Browse to an exported vCard/CSV file.",
            ),
        }
    }
    ui.add_space(6.0);
}

/// The book the Contacts sync should read: the user's pick, else
/// (Thunderbird only) the first detected book.
pub(crate) fn resolved_contacts_book(s: &Settings) -> Option<PathBuf> {
    if !s.contacts_book.as_os_str().is_empty() {
        return Some(s.contacts_book.clone());
    }
    match s.contacts_source {
        ContactsSource::Thunderbird => detected_address_books(&s.contacts_source)
            .into_iter()
            .next(),
        _ => None,
    }
}

/// Address books discoverable for a source. Thunderbird profiles are scanned;
/// Mailcraft / Local expect a user-picked export.
fn detected_address_books(source: &ContactsSource) -> Vec<PathBuf> {
    match source {
        ContactsSource::Thunderbird => thunderbird_books(),
        _ => Vec::new(),
    }
}

/// Actual Thunderbird address books under `~/.thunderbird/<profile>/`:
/// one SQLite file per book — `abook.sqlite` (Personal) and
/// `history.sqlite` (Collected Addresses, auto-harvested recent mail
/// contacts), plus any sibling `*.sqlite` with the address-book schema
/// (user-created / CardDAV books). Plus the usual Flatpak and XDG
/// roots. Cached: the filesystem is rescanned when the app restarts.
fn thunderbird_books() -> Vec<PathBuf> {
    static BOOKS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    BOOKS
        .get_or_init(|| {
            let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
                return Vec::new();
            };
            let mut roots = vec![
                home.join(".thunderbird"),
                home.join(".var/app/org.mozilla.Thunderbird/.thunderbird"),
                home.join(".var/app/org.mozilla.Thunderbird/config/thunderbird"),
                home.join(".config/thunderbird"),
                home.join(".local/share/thunderbird"),
            ];
            if let Some(x) = std::env::var_os("XDG_CONFIG_HOME") {
                roots.push(PathBuf::from(x).join("thunderbird"));
            }
            if let Some(x) = std::env::var_os("XDG_DATA_HOME") {
                roots.push(PathBuf::from(x).join("thunderbird"));
            }
            let mut out = Vec::new();
            for root in roots {
                collect_abook_files(&root, 0, &mut out);
            }
            // Sibling per-book files in each profile that contains a
            // known book file (schema-sniffed, so e.g. the message DB
            // in the same profile is not offered).
            let mut profiles: Vec<PathBuf> = out
                .iter()
                .filter_map(|p| p.parent().map(|d| d.to_path_buf()))
                .collect();
            profiles.sort();
            profiles.dedup();
            for profile in profiles {
                let Ok(entries) = std::fs::read_dir(&profile) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let path = entry.path();
                    let is_sqlite = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("sqlite"));
                    if is_sqlite && !out.contains(&path) && is_address_book_sqlite(&path) {
                        out.push(path);
                    }
                }
            }
            out.sort();
            out.dedup();
            out
        })
        .clone()
}

fn collect_abook_files(root: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            collect_abook_files(&path, depth + 1, out);
        } else if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| {
                n.eq_ignore_ascii_case("abook.sqlite")
                    || n.eq_ignore_ascii_case("history.sqlite")
            })
        {
            out.push(path);
        }
    }
}

/// Which book a well-known Thunderbird file is, e.g. Personal vs
/// Collected Addresses; anything else is shown by file name.
fn book_kind_label(path: &Path) -> String {
    let file = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    if file.eq_ignore_ascii_case("abook.sqlite") {
        "Personal Address Book".to_string()
    } else if file.eq_ignore_ascii_case("history.sqlite") {
        "Collected Addresses".to_string()
    } else {
        file.to_string()
    }
}

/// Profile + book, e.g. `ftp9rg59.default-default — Personal Address
/// Book (1 contacts)`.
fn book_label(path: &Path) -> String {
    let profile = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("address book");
    let kind = book_kind_label(path);
    match book_card_count(path) {
        Some(1) => format!("{profile} — {kind} (1 contact)"),
        Some(n) => format!("{profile} — {kind} ({n} contacts)"),
        None => format!("{profile} — {kind}"),
    }
}

/// Open a Thunderbird book read-only without locking/writing the
/// profile: immutable URI first (as in iPhoneMagic), plain read-only
/// as fallback. Recent WAL-resident changes are invisible to the
/// immutable open; acceptable for detection/counts in Settings.
fn open_book_readonly(path: &Path) -> Option<rusqlite::Connection> {
    let encoded = path
        .to_string_lossy()
        .replace('%', "%25")
        .replace('?', "%3F")
        .replace('#', "%23");
    let uri = format!("file:{encoded}?immutable=1");
    rusqlite::Connection::open_with_flags(
        &uri,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )
    .or_else(|_| rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY))
    .ok()
}

/// True when `path` carries the Thunderbird address-book schema
/// (`properties`/`lists`/`list_cards`), i.e. is a per-book file
/// rather than some other profile database.
fn is_address_book_sqlite(path: &Path) -> bool {
    let Some(conn) = open_book_readonly(path) else {
        return false;
    };
    let n: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' \
             AND name IN ('properties', 'lists', 'list_cards')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    n == 3
}

/// Distinct cards in a detected Thunderbird book, cached once per run
/// (labels render every frame). None for non-Thunderbird files.
fn book_card_count(path: &Path) -> Option<usize> {
    static COUNTS: OnceLock<HashMap<PathBuf, usize>> = OnceLock::new();
    let counts = COUNTS.get_or_init(|| {
        thunderbird_books()
            .iter()
            .filter_map(|book| {
                let conn = open_book_readonly(book)?;
                let n: i64 = conn
                    .query_row("SELECT count(DISTINCT card) FROM properties", [], |r| {
                        r.get(0)
                    })
                    .ok()?;
                Some((book.clone(), n.max(0) as usize))
            })
            .collect()
    });
    counts.get(path).copied()
}

/// Mailcraft data dir on Linux (native/XDG/Flatpak), if present.
/// Detection only: Mailcraft's mailbox format is private, so the
/// supported path is export (vCard/CSV) in Mailcraft, then import.
fn mailcraft_root() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let mut roots = vec![
        home.join(".config/mailcraft"),
        home.join(".local/share/mailcraft"),
        home.join(".var/app/com.mailcraft.MailCraft/.config/mailcraft"),
    ];
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME") {
        roots.push(PathBuf::from(x).join("mailcraft"));
    }
    if let Some(x) = std::env::var_os("XDG_DATA_HOME") {
        roots.push(PathBuf::from(x).join("mailcraft"));
    }
    roots.into_iter().find(|r| r.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_labels_for_known_books() {
        assert_eq!(
            book_kind_label(Path::new("/p/abook.sqlite")),
            "Personal Address Book"
        );
        assert_eq!(
            book_kind_label(Path::new("/p/history.sqlite")),
            "Collected Addresses"
        );
        assert_eq!(book_kind_label(Path::new("/p/custom.sqlite")), "custom.sqlite");
    }

    #[test]
    fn schema_sniff_distinguishes_books_from_other_profile_dbs() {
        let dir = std::env::temp_dir().join(format!(
            "iphonemagic-contacts-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let book = dir.join("book.sqlite");
        let other = dir.join("other.sqlite");
        {
            let c = rusqlite::Connection::open(&book).unwrap();
            c.execute_batch(
                "CREATE TABLE properties (card TEXT, name TEXT, value TEXT);
                 CREATE TABLE lists (uid TEXT, name TEXT, nickName TEXT, description TEXT);
                 CREATE TABLE list_cards (list TEXT, card TEXT);",
            )
            .unwrap();
        }
        {
            let c = rusqlite::Connection::open(&other).unwrap();
            c.execute_batch("CREATE TABLE messages (id INTEGER);").unwrap();
        }
        assert!(is_address_book_sqlite(&book));
        assert!(!is_address_book_sqlite(&other));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
