//! # Contacts: model, Thunderbird reader, workspace merge
//!
//! Three-way contacts model (Phase 4): a selected desktop address
//! book (read-only source, e.g. a Thunderbird book file) is imported
//! and merged into an app-internal editable workspace persisted as
//! JSON in the state dir. The workspace is the third node; the phone
//! leg (MobileSync) is a later slice — see
//! `.agent-os/specs/music-write-back/tasks.md` Phase 4. The desktop
//! source file is never written or locked (immutable read-only open,
//! as in iPhoneMagic's `read_thunderbird`).

use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// One labelled contact value (email/phone), mirroring iPhoneMagic's
/// entry rows: label input + value input per row in the form.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ContactEntry {
    #[serde(default = "default_entry_label")]
    pub label: String,
    pub value: String,
}

fn default_entry_label() -> String {
    "Other".to_string()
}

impl ContactEntry {
    pub fn new(value: impl Into<String>) -> Self {
        Self { label: default_entry_label(), value: value.into() }
    }
}

impl From<&str> for ContactEntry {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for ContactEntry {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

/// Workspace JSON migration: older files stored plain strings;
/// accept both `"a@x"` and `{"label":"Work","value":"a@x"}`.
fn de_entries<'de, D>(deserializer: D) -> std::result::Result<Vec<ContactEntry>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum In {
        Simple(String),
        Full(ContactEntry),
    }
    let v = Vec::<In>::deserialize(deserializer)?;
    Ok(v.into_iter()
        .map(|i| match i {
            In::Simple(s) => ContactEntry::new(s),
            In::Full(e) => e,
        })
        .collect())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Contact {
    /// Workspace-local id (stable across merges for a matched record).
    pub id: u64,
    /// Source identity: Thunderbird card id or vCard UID.
    #[serde(default)]
    pub source_uid: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub first_name: String,
    #[serde(default)]
    pub last_name: String,
    #[serde(default)]
    pub organization: String,
    #[serde(default, deserialize_with = "de_entries")]
    pub emails: Vec<ContactEntry>,
    #[serde(default, deserialize_with = "de_entries")]
    pub phones: Vec<ContactEntry>,
    /// Single-line formatted addresses (vCard ADR / phone address
    /// children joined for display; written back to TB as ADR).
    #[serde(default)]
    pub addresses: Vec<String>,
    #[serde(default)]
    pub urls: Vec<String>,
    #[serde(default)]
    pub note: String,
    /// iPhone (MobileSync) root record id, once this contact exists
    /// on the device. None = not on the phone yet.
    #[serde(default)]
    pub device_id: Option<i64>,
    /// Scalar fields our editor does not surface but the phone/TB
    /// records carry (middle name, nickname, job title, birthday…).
    /// Preserved through workspace round-trips and echoed on push.
    #[serde(default)]
    pub extra_scalars: std::collections::HashMap<String, String>,
}

impl Contact {
    pub fn primary_email(&self) -> &str {
        self.emails.first().map(|e| e.value.as_str()).unwrap_or("")
    }

    /// Identity keys in match-priority order. Cross-source records
    /// (Thunderbird UID vs iPhone id) share none of the strong keys,
    /// so email/name tiers bridge them; name-only is the weakest tier
    /// and must be treated as a review candidate by callers doing
    /// destructive merges (import refresh uses it conservatively and
    /// only fills empty fields + unions entries).
    fn identity_keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        let uid = self.source_uid.trim().to_ascii_lowercase();
        if !uid.is_empty() {
            keys.push(format!("uid:{uid}"));
        }
        if let Some(id) = self.device_id {
            keys.push(format!("phone:{id}"));
        }
        let email = self.primary_email().trim().to_ascii_lowercase();
        if !email.is_empty() {
            keys.push(format!("email:{email}"));
        }
        let name = format!(
            "{}|{}",
            self.display_name.trim().to_ascii_lowercase(),
            self.organization.trim().to_ascii_lowercase()
        );
        if !name.starts_with('|') {
            keys.push(format!("name:{name}"));
        }
        keys
    }
}

/// How incoming records that match an existing workspace contact
/// are combined on import. `Manual` (default): strong matches
/// (shared UID / iPhone id / email) merge automatically — duplicate
/// emails/phones are skipped, the rest union — while name-only
/// matches and scalar-field conflicts wait for the wizard review.
/// `Auto`: every identity tier merges immediately (legacy behaviour).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MergeMode {
    #[default]
    Manual,
    Auto,
}

/// Stable key identifying an incoming record in merge decisions.
pub fn merge_decision_key(c: &Contact) -> String {
    c.identity_keys()
        .into_iter()
        .next()
        .unwrap_or_else(|| format!("name:{}", c.display_name.trim().to_ascii_lowercase()))
}

/// One incoming record matched against the workspace that needs a
/// human decision in Manual mode: either a strong match whose scalar
/// fields conflict, or a name-only probable match (`strong=false`).
#[derive(Clone, Debug)]
pub struct ReviewPair {
    pub existing_id: u64,
    pub incoming: Contact,
    pub strong: bool,
    /// Scalar field labels that differ (strong) or ["name match only"].
    pub differing: Vec<String>,
}

fn scalar_conflicts(a: &Contact, b: &Contact) -> Vec<String> {
    let mut out = Vec::new();
    for (label, x, y) in [
        ("display name", &a.display_name, &b.display_name),
        ("first name", &a.first_name, &b.first_name),
        ("last name", &a.last_name, &b.last_name),
        ("organization", &a.organization, &b.organization),
        ("note", &a.note, &b.note),
    ] {
        if !x.trim().is_empty() && !y.trim().is_empty() && !x.eq_ignore_ascii_case(y.trim()) {
            out.push(label.to_string());
        }
    }
    out
}

/// Classify incoming records against the workspace for wizard
/// review: strong matches with differing scalar fields, plus
/// name-only probable matches with no strong key in common.
pub fn find_review_pairs(existing: &[Contact], incoming: &[Contact]) -> Vec<ReviewPair> {
    let mut strong_index: HashMap<String, usize> = HashMap::new();
    let mut name_index: HashMap<String, usize> = HashMap::new();
    for (i, c) in existing.iter().enumerate() {
        for key in c.identity_keys() {
            if let Some(name) = key.strip_prefix("name:") {
                name_index.entry(name.to_string()).or_insert(i);
            } else {
                strong_index.entry(key).or_insert(i);
            }
        }
    }
    let mut pairs = Vec::new();
    for inc in incoming {
        let keys = inc.identity_keys();
        let strong_idx = keys
            .iter()
            .filter(|k| !k.starts_with("name:"))
            .find_map(|k| strong_index.get(k).copied());
        if let Some(i) = strong_idx {
            let differing = scalar_conflicts(&existing[i], inc);
            if !differing.is_empty() {
                pairs.push(ReviewPair {
                    existing_id: existing[i].id,
                    incoming: inc.clone(),
                    strong: true,
                    differing,
                });
            }
            continue;
        }
        if let Some(i) = keys
            .iter()
            .find_map(|k| k.strip_prefix("name:"))
            .and_then(|n| name_index.get(n).copied())
        {
            pairs.push(ReviewPair {
                existing_id: existing[i].id,
                incoming: inc.clone(),
                strong: false,
                differing: vec!["name match only".to_string()],
            });
        }
    }
    pairs
}

/// Merge with per-record review decisions (keyed by
/// `merge_decision_key`): 0 = merge (incoming scalars win, entries
/// union), 1 = keep workspace scalars (incoming fills empties,
/// entries union), 2 = keep separate (append as its own record).
/// Undecided strong matches merge; undecided name-only matches stay
/// separate. Appended records register their keys so later incoming
/// records from the same source dedupe into them.
pub fn merge_with_review(
    mut existing: Vec<Contact>,
    incoming: Vec<Contact>,
    decisions: &HashMap<String, u8>,
) -> Vec<Contact> {
    let mut by_key: HashMap<String, usize> = HashMap::new();
    let mut merged: Vec<Contact> = Vec::with_capacity(existing.len() + incoming.len());
    for contact in existing.drain(..) {
        let keys = contact.identity_keys();
        if keys.iter().any(|k| by_key.contains_key(k)) {
            continue;
        }
        let index = merged.len();
        for key in keys {
            by_key.entry(key).or_insert(index);
        }
        merged.push(contact);
    }
    let mut next_id = merged.iter().map(|c| c.id).max().unwrap_or(0) + 1;
    let append = |merged: &mut Vec<Contact>, by_key: &mut HashMap<String, usize>, mut contact: Contact, next_id: &mut u64| {
        let index = merged.len();
        for key in contact.identity_keys() {
            by_key.entry(key).or_insert(index);
        }
        contact.id = *next_id;
        *next_id += 1;
        merged.push(contact);
    };
    for contact in incoming {
        let keys = contact.identity_keys();
        let strong_idx = keys
            .iter()
            .filter(|k| !k.starts_with("name:"))
            .find_map(|k| by_key.get(k).copied());
        let name_idx = keys
            .iter()
            .find_map(|k| k.strip_prefix("name:"))
            .and_then(|n| by_key.get(&format!("name:{n}")).copied());
        let decision = decisions.get(&merge_decision_key(&contact)).copied();
        if let Some(i) = strong_idx {
            match decision {
                Some(1) => merged[i] = merge_records(&merged[i], contact, false),
                Some(2) => append(&mut merged, &mut by_key, contact, &mut next_id),
                _ => merged[i] = merge_records(&merged[i], contact, true),
            }
        } else if let Some(i) = name_idx {
            if decision == Some(0) {
                merged[i] = merge_records(&merged[i], contact, true);
            } else {
                append(&mut merged, &mut by_key, contact, &mut next_id);
            }
        } else {
            append(&mut merged, &mut by_key, contact, &mut next_id);
        }
    }
    merged
}

/// Merge honoring the configured mode (Manual = strong tiers merge,
/// name-only stays separate until reviewed; Auto = all tiers merge).
pub fn merge_contacts_mode(
    existing: Vec<Contact>,
    incoming: Vec<Contact>,
    mode: MergeMode,
) -> Vec<Contact> {
    match mode {
        MergeMode::Auto => merge_contacts(existing, incoming),
        MergeMode::Manual => merge_with_review(existing, incoming, &HashMap::new()),
    }
}

/// Merge imported contacts into the existing workspace (idempotent
/// refresh): keyed records replace their workspace copy keeping its
/// id; unknown records append with fresh ids. Duplicate keys already
/// in the workspace collapse to the first occurrence. Matches try
/// identity tiers in order (source UID, phone id, email, name+org);
/// a matched record keeps the existing workspace id, fills its empty
/// fields from the existing record, and unions email/phone entries so
/// cross-source merges (Thunderbird card + iPhone copy of the same
/// person) lose nothing.
pub fn merge_contacts(mut existing: Vec<Contact>, incoming: Vec<Contact>) -> Vec<Contact> {
    let mut by_key: HashMap<String, usize> = HashMap::new();
    let mut merged: Vec<Contact> = Vec::with_capacity(existing.len() + incoming.len());
    for contact in existing.drain(..) {
        let keys = contact.identity_keys();
        if keys.iter().any(|k| by_key.contains_key(k)) {
            continue;
        }
        let index = merged.len();
        for key in keys {
            by_key.entry(key).or_insert(index);
        }
        merged.push(contact);
    }
    let mut next_id = merged.iter().map(|c| c.id).max().unwrap_or(0) + 1;
    for contact in incoming {
        let found = contact
            .identity_keys()
            .iter()
            .find_map(|k| by_key.get(k).copied());
        match found {
            Some(index) => merged[index] = merge_records(&merged[index], contact, true),
            None => {
                let index = merged.len();
                for key in contact.identity_keys() {
                    by_key.entry(key).or_insert(index);
                }
                let mut contact = contact;
                contact.id = next_id;
                next_id += 1;
                merged.push(contact);
            }
        }
    }
    merged
}

/// Combine an existing workspace record with its incoming refresh.
/// `incoming_wins`: incoming non-empty scalars win, existing fills
/// empties. Otherwise existing scalars win and incoming fills
/// empties. Either way identities from both sides are kept and
/// email/phone entries union (case-insensitive, duplicates skipped).
fn merge_records(existing: &Contact, mut incoming: Contact, incoming_wins: bool) -> Contact {
    let id = existing.id;
    if !incoming_wins {
        // Keep-existing: start from the workspace record, fill gaps.
        let mut result = existing.clone();
        if result.source_uid.is_empty() {
            result.source_uid = incoming.source_uid.clone();
        }
        if result.device_id.is_none() {
            result.device_id = incoming.device_id;
        }
        if result.display_name.is_empty() {
            result.display_name = incoming.display_name.clone();
        }
        if result.first_name.is_empty() {
            result.first_name = incoming.first_name.clone();
        }
        if result.last_name.is_empty() {
            result.last_name = incoming.last_name.clone();
        }
        if result.organization.is_empty() {
            result.organization = incoming.organization.clone();
        }
        if result.note.is_empty() {
            result.note = incoming.note.clone();
        }
        for (k, v) in &incoming.extra_scalars {
            result.extra_scalars.entry(k.clone()).or_insert_with(|| v.clone());
        }
        for e in &incoming.emails {
            if !result.emails.iter().any(|x| x.value.eq_ignore_ascii_case(&e.value)) {
                result.emails.push(e.clone());
            }
        }
        for p in &incoming.phones {
            if !result.phones.iter().any(|x| x.value.eq_ignore_ascii_case(&p.value)) {
                result.phones.push(p.clone());
            }
        }
        for a in &incoming.addresses {
            if !result.addresses.iter().any(|x| x.eq_ignore_ascii_case(a)) {
                result.addresses.push(a.clone());
            }
        }
        for u in &incoming.urls {
            if !result.urls.iter().any(|x| x.eq_ignore_ascii_case(u)) {
                result.urls.push(u.clone());
            }
        }
        result.id = id;
        return result;
    }
    if incoming.source_uid.is_empty() {
        incoming.source_uid = existing.source_uid.clone();
    }
    if incoming.device_id.is_none() {
        incoming.device_id = existing.device_id;
    }
    if incoming.display_name.is_empty() {
        incoming.display_name = existing.display_name.clone();
    }
    if incoming.first_name.is_empty() {
        incoming.first_name = existing.first_name.clone();
    }
    if incoming.last_name.is_empty() {
        incoming.last_name = existing.last_name.clone();
    }
    if incoming.organization.is_empty() {
        incoming.organization = existing.organization.clone();
    }
    if incoming.note.is_empty() {
        incoming.note = existing.note.clone();
    }
    for (k, v) in &existing.extra_scalars {
        incoming.extra_scalars.entry(k.clone()).or_insert_with(|| v.clone());
    }
    let mut emails = existing.emails.clone();
    for e in &incoming.emails {
        if !emails.iter().any(|x| x.value.eq_ignore_ascii_case(&e.value)) {
            emails.push(e.clone());
        }
    }
    incoming.emails = emails;
    let mut phones = existing.phones.clone();
    for p in &incoming.phones {
        if !phones.iter().any(|x| x.value.eq_ignore_ascii_case(&p.value)) {
            phones.push(p.clone());
        }
    }
    incoming.phones = phones;
    let mut addresses = existing.addresses.clone();
    for a in &incoming.addresses {
        if !addresses.iter().any(|x| x.eq_ignore_ascii_case(a)) {
            addresses.push(a.clone());
        }
    }
    incoming.addresses = addresses;
    let mut urls = existing.urls.clone();
    for u in &incoming.urls {
        if !urls.iter().any(|x| x.eq_ignore_ascii_case(u)) {
            urls.push(u.clone());
        }
    }
    incoming.urls = urls;
    incoming.id = id;
    incoming
}

pub fn workspace_path(state_dir: &Path) -> PathBuf {
    state_dir.join("contacts-workspace.json")
}

pub fn load_workspace(state_dir: &Path) -> Result<Vec<Contact>> {
    let path = workspace_path(state_dir);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("read contacts workspace {}", path.display()))?;
    serde_json::from_str(&text)
        .with_context(|| format!("parse contacts workspace {}", path.display()))
}

pub fn save_workspace(state_dir: &Path, contacts: &[Contact]) -> Result<()> {
    std::fs::create_dir_all(state_dir)
        .with_context(|| format!("create state dir {}", state_dir.display()))?;
    let path = workspace_path(state_dir);
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(contacts)?;
    std::fs::write(&tmp, text)
        .with_context(|| format!("write contacts workspace {}", tmp.display()))?;
    std::fs::rename(&tmp, &path)
        .with_context(|| format!("replace contacts workspace {}", path.display()))?;
    Ok(())
}

/// Import a Thunderbird book into the workspace: read-only source,
/// merge by identity key honoring `mode`, persist, return
/// (workspace, imported count).
pub fn import_thunderbird(
    state_dir: &Path,
    book: &Path,
    mode: MergeMode,
) -> Result<(Vec<Contact>, usize)> {
    let incoming = read_thunderbird_book(book)?;
    let count = incoming.len();
    let existing = load_workspace(state_dir)?;
    let merged = merge_contacts_mode(existing, incoming, mode);
    save_workspace(state_dir, &merged)?;
    Ok((merged, count))
}

/// Write the workspace back into a Thunderbird book file (the
/// *Sync to Thunderbird* direction). Additive upsert by card id:
/// contacts originating in the book keep their card id, phone/manual
/// contacts get a fresh UUID, and cards present in the book but not
/// in the workspace are left untouched (nothing is ever deleted).
/// The book file is backed up to `<book>.iphonemagic.bak` first.
/// Thunderbird locks its book while running, so this fails cleanly
/// with a "close Thunderbird" message instead of corrupting it.
/// Returns (written count, backup path).
pub fn write_thunderbird_book(book: &Path, contacts: &mut Vec<Contact>) -> Result<(usize, PathBuf)> {
    if contacts.is_empty() {
        anyhow::bail!("workspace is empty; nothing to sync to Thunderbird");
    }
    let mut backup_os = book.as_os_str().to_os_string();
    backup_os.push(".iphonemagic.bak");
    let backup = PathBuf::from(backup_os);
    std::fs::copy(book, &backup).with_context(|| {
        format!("back up {} to {}", book.display(), backup.display())
    })?;

    let mut conn = Connection::open_with_flags(book, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|e| anyhow::anyhow!("open {} for writing failed ({e}); close Thunderbird first — it locks its address book while running", book.display()))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs().to_string())
        .unwrap_or_default();
    let tx = conn.transaction()?;
    for contact in contacts.iter_mut() {
        if contact.source_uid.is_empty() {
            contact.source_uid = uuid::Uuid::new_v4().to_string();
        }
        let popularity: Option<String> = tx
            .query_row(
                "SELECT value FROM properties WHERE card = ?1 AND name = 'PopularityIndex'",
                [&contact.source_uid],
                |r| r.get(0),
            )
            .ok();
        tx.execute("DELETE FROM properties WHERE card = ?1", [&contact.source_uid])?;
        let vcard = contacts_to_vcard(std::slice::from_ref(contact));
        let display = if contact.display_name.trim().is_empty() {
            format!("{} {}", contact.first_name, contact.last_name).trim().to_string()
        } else {
            contact.display_name.clone()
        };
        let mut insert = tx.prepare("INSERT INTO properties (card, name, value) VALUES (?1, ?2, ?3)")?;
        for (name, value) in [
            ("_vCard", vcard),
            ("DisplayName", display),
            ("LastModifiedDate", now.clone()),
            ("PopularityIndex", popularity.unwrap_or_else(|| "0".to_string())),
        ] {
            insert.execute(rusqlite::params![contact.source_uid, name, value])?;
        }
        if let Some(email) = contact.emails.first() {
            insert.execute(rusqlite::params![
                contact.source_uid,
                "PrimaryEmail",
                email.value
            ])?;
        }
        drop(insert);
    }
    tx.commit()?;
    Ok((contacts.len(), backup))
}

fn is_thunderbird_argv0(argv0: &str) -> bool {
    // /usr/lib/thunderbird/thunderbird, thunderbird-bin (children),
    // Flatpak org.mozilla.Thunderbird paths — all carry the name.
    argv0.to_ascii_lowercase().contains("thunderbird")
}

/// Is a Thunderbird process currently running? Linux `/proc` scan:
/// matches on `comm` (the 15-char truncated process name) or argv[0].
/// Thunderbird locks its address book while running, so callers must
/// send the user to close it before any write-back sync.
pub fn thunderbird_running() -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    let me = std::process::id();
    for entry in entries.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if pid == me {
            continue;
        }
        if let Ok(comm) = std::fs::read_to_string(format!("/proc/{pid}/comm")) {
            let comm = comm.trim().to_ascii_lowercase();
            if comm.contains("thunderbird") {
                return true;
            }
        }
        if let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) {
            let argv0 = String::from_utf8_lossy(cmdline.split(|b| *b == 0).next().unwrap_or(&[]));
            if is_thunderbird_argv0(&argv0) {
                return true;
            }
        }
    }
    false
}

/// Sync the workspace into the selected Thunderbird book and persist
/// any newly assigned card ids back into the workspace. Refuses
/// while Thunderbird is running (it locks the book); the UI detects
/// the same condition up front and prompts the user to close it.
pub fn sync_to_thunderbird(
    state_dir: &Path,
    book: &Path,
) -> Result<(Vec<Contact>, usize, PathBuf)> {
    if thunderbird_running() {
        anyhow::bail!(
            "Thunderbird is open; close it first, then sync — it locks its address book while running"
        );
    }
    let mut workspace = load_workspace(state_dir)?;
    let (count, backup) = write_thunderbird_book(book, &mut workspace)?;
    save_workspace(state_dir, &workspace)?;
    Ok((workspace, count, backup))
}

fn open_book_readonly(path: &Path) -> Result<Connection> {
    let encoded = path
        .to_string_lossy()
        .replace('%', "%25")
        .replace('?', "%3F")
        .replace('#', "%23");
    let uri = format!("file:{encoded}?immutable=1");
    Connection::open_with_flags(
        &uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )
    .or_else(|_| Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY))
    .with_context(|| format!("open address book {}", path.display()))
}

/// Read a Thunderbird address-book file (`abook.sqlite`,
/// `history.sqlite`, or any per-book file with the same schema)
/// without writing to or locking the profile. Cards carry a `_vCard`
/// property; DisplayName/PrimaryEmail are the fallback for partially
/// migrated cards.
pub fn read_thunderbird_book(path: &Path) -> Result<Vec<Contact>> {
    let conn = open_book_readonly(path)?;
    let mut cards: HashMap<String, Vec<(String, String)>> = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT card, name, value FROM properties ORDER BY card, rowid")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (card, name, value) = row?;
            cards.entry(card).or_default().push((name, value));
        }
    }
    let mut ids: Vec<String> = cards.keys().cloned().collect();
    ids.sort();
    let mut contacts = Vec::new();
    for id in ids {
        let fields = cards.remove(&id).unwrap_or_default();
        if let Some(vcard) = fields
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("_vCard"))
            .map(|(_, value)| value)
        {
            let mut parsed = parse_vcard_text(vcard);
            if !parsed.is_empty() {
                for contact in &mut parsed {
                    if contact.source_uid.is_empty() {
                        contact.source_uid = id.clone();
                    }
                }
                contacts.extend(parsed);
                continue;
            }
        }
        let mut contact = Contact {
            source_uid: id,
            ..Default::default()
        };
        for (name, value) in fields {
            match name.as_str() {
                "DisplayName" => contact.display_name = value,
                "PrimaryEmail" => contact.emails.push(ContactEntry::new(value)),
                _ => {}
            }
        }
        contacts.push(contact);
    }
    Ok(contacts)
}

fn vcard_unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// vCard TYPE token for an entry label (simple labels only).
fn export_type(label: &str) -> String {
    let t = label.trim().to_ascii_lowercase().replace(' ', "-");
    if !t.is_empty() && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        t
    } else {
        "other".to_string()
    }
}

fn vcard_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace(',', "\\,")
        .replace(';', "\\;")
}

/// Display label from a vCard TYPE parameter list (WORK, CELL, …).
fn vcard_type_label<'a>(params: impl Iterator<Item = &'a str>) -> String {
    for p in params {
        if let Some((k, v)) = p.split_once('=') {
            if k.trim().eq_ignore_ascii_case("TYPE") {
                let first = v.trim().split(',').next().unwrap_or("");
                return match first.to_ascii_lowercase().as_str() {
                    "work" => "Work".into(),
                    "cell" | "mobile" => "Mobile".into(),
                    "home" => "Home".into(),
                    "iphone" => "iPhone".into(),
                    "fax" => "Fax".into(),
                    "" => "Other".into(),
                    other => {
                        let mut cs = other.chars();
                        cs.next()
                            .map(|f| f.to_ascii_uppercase().to_string() + cs.as_str())
                            .unwrap_or_else(|| "Other".into())
                    }
                };
            }
        }
    }
    "Other".into()
}

/// Parse vCard text (one or more cards) into contacts. Handles the
/// fields our model carries; unknown properties are ignored.
pub fn parse_vcard_text(text: &str) -> Vec<Contact> {
    // Unfold continuation lines (leading space/tab).
    let mut lines: Vec<String> = Vec::new();
    for raw in text.lines() {
        if (raw.starts_with(' ') || raw.starts_with('\t')) && !lines.is_empty() {
            let last = lines.len() - 1;
            lines[last].push_str(raw.trim_start());
        } else {
            lines.push(raw.trim_end().to_string());
        }
    }
    let mut contacts = Vec::new();
    let mut current: Option<Contact> = None;
    let finish = |c: &mut Contact| {
        if c.display_name.is_empty() {
            c.display_name = format!("{} {}", c.first_name, c.last_name).trim().to_string();
        }
    };
    for line in &lines {
        let upper = line.to_ascii_uppercase();
        if upper == "BEGIN:VCARD" {
            current = Some(Contact::default());
            continue;
        }
        if upper == "END:VCARD" {
            if let Some(mut c) = current.take() {
                finish(&mut c);
                contacts.push(c);
            }
            continue;
        }
        let Some(contact) = current.as_mut() else { continue };
        let Some(colon) = line.find(':') else { continue };
        let name = line[..colon]
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_uppercase();
        let label = vcard_type_label(line[..colon].split(';').skip(1));
        let value = vcard_unescape(line[colon + 1..].trim());
        match name.as_str() {
            "N" => {
                let parts: Vec<&str> = value.split(';').collect();
                contact.last_name = parts.first().unwrap_or(&"").to_string();
                contact.first_name = parts.get(1).unwrap_or(&"").to_string();
            }
            "FN" => contact.display_name = value,
            "ORG" => contact.organization = value.split(';').next().unwrap_or("").to_string(),
            "EMAIL" => {
                if !value.is_empty() {
                    contact.emails.push(ContactEntry { label: label.clone(), value });
                }
            }
            "TEL" => {
                let v = value.strip_prefix("tel:").unwrap_or(&value).to_string();
                if !v.is_empty() {
                    contact.phones.push(ContactEntry { label: label.clone(), value: v });
                }
            }
            "ADR" => {
                // ADR components: pobox;ext;street;city;region;zip;country
                let parts: Vec<&str> = value.split(';').collect();
                let formatted = parts
                    .iter()
                    .filter(|p| !p.trim().is_empty())
                    .map(|p| p.trim())
                    .collect::<Vec<_>>()
                    .join(", ");
                if !formatted.is_empty() {
                    contact.addresses.push(formatted);
                }
            }
            "URL" => {
                if !value.is_empty() {
                    contact.urls.push(value);
                }
            }
            "UID" => contact.source_uid = value,
            "NOTE" => contact.note = value,
            _ => {}
        }
    }
    if let Some(mut c) = current.take() {
        finish(&mut c);
        contacts.push(c);
    }
    contacts
}

/// Serialise the workspace as vCard text for export to Thunderbird /
/// Mailcraft (their import paths), one card per contact.
pub fn contacts_to_vcard(contacts: &[Contact]) -> String {
    let mut out = String::new();
    for c in contacts {
        out.push_str("BEGIN:VCARD\r\nVERSION:3.0\r\n");
        if !c.source_uid.is_empty() {
            out.push_str(&format!("UID:{}\r\n", vcard_escape(&c.source_uid)));
        }
        out.push_str(&format!(
            "N:{};{};;;\r\n",
            vcard_escape(&c.last_name),
            vcard_escape(&c.first_name)
        ));
        let display = if c.display_name.is_empty() {
            format!("{} {}", c.first_name, c.last_name).trim().to_string()
        } else {
            c.display_name.clone()
        };
        out.push_str(&format!("FN:{}\r\n", vcard_escape(display.trim())));
        if !c.organization.is_empty() {
            out.push_str(&format!("ORG:{}\r\n", vcard_escape(&c.organization)));
        }
        for email in &c.emails {
            out.push_str(&format!(
                "EMAIL;TYPE={}:{}\r\n",
                export_type(&email.label),
                vcard_escape(&email.value)
            ));
        }
        for phone in &c.phones {
            out.push_str(&format!(
                "TEL;TYPE={}:{}\r\n",
                export_type(&phone.label),
                vcard_escape(&phone.value)
            ));
        }
        for address in &c.addresses {
            out.push_str(&format!("ADR:;;{};;;;\r\n", vcard_escape(address)));
        }
        for url in &c.urls {
            out.push_str(&format!("URL:{}\r\n", vcard_escape(url)));
        }
        if !c.note.is_empty() {
            out.push_str(&format!("NOTE:{}\r\n", vcard_escape(&c.note)));
        }
        out.push_str("END:VCARD\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contact(uid: &str, email: &str) -> Contact {
        Contact {
            source_uid: uid.to_string(),
            emails: vec![ContactEntry::new(email)],
            ..Default::default()
        }
    }

    #[test]
    fn parses_vcard_core_fields() {
        let text = "BEGIN:VCARD\r\nVERSION:3.0\r\nN:Doe;Jane;;;\r\nFN:Jane Doe\r\n\
                    ORG:ACME\r\nEMAIL;TYPE=WORK:jane@example.test\r\nTEL:+1 555 0100\r\n\
                    UID:card-1\r\nEND:VCARD\r\n";
        let parsed = parse_vcard_text(text);
        assert_eq!(parsed.len(), 1);
        let c = &parsed[0];
        assert_eq!(c.first_name, "Jane");
        assert_eq!(c.last_name, "Doe");
        assert_eq!(c.display_name, "Jane Doe");
        assert_eq!(c.organization, "ACME");
        assert_eq!(c.emails.iter().map(|e| e.value.as_str()).collect::<Vec<_>>(), vec!["jane@example.test"]);
        assert_eq!(c.phones.iter().map(|e| e.value.as_str()).collect::<Vec<_>>(), vec!["+1 555 0100"]);
        assert_eq!(c.source_uid, "card-1");
    }

    #[test]
    fn reads_thunderbird_vcard_and_fallback_cards() {
        let dir = std::env::temp_dir().join(format!("iphonemagic-contacts-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("abook.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE properties (card TEXT, name TEXT, value TEXT);\n                 CREATE TABLE lists (uid TEXT, name TEXT, nickName TEXT, description TEXT);\n                 CREATE TABLE list_cards (list TEXT, card TEXT);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO properties VALUES ('card-1', '_vCard', ?)",
                ["BEGIN:VCARD\nVERSION:3.0\nN:Source;Thunderbird;;;\nFN:Thunderbird Source\nEMAIL;TYPE=WORK:source@example.test\nEND:VCARD"],
            )
            .unwrap();
            conn.execute("INSERT INTO properties VALUES ('card-2', 'DisplayName', 'Fallback Person')", []).unwrap();
            conn.execute("INSERT INTO properties VALUES ('card-2', 'PrimaryEmail', 'fallback@example.test')", []).unwrap();
        }
        let contacts = read_thunderbird_book(&path).unwrap();
        assert_eq!(contacts.len(), 2);
        let tb = contacts.iter().find(|c| c.source_uid == "card-1").unwrap();
        assert_eq!(tb.display_name, "Thunderbird Source");
        assert_eq!(tb.primary_email(), "source@example.test");
        let fb = contacts.iter().find(|c| c.source_uid == "card-2").unwrap();
        assert_eq!(fb.display_name, "Fallback Person");
        assert_eq!(fb.primary_email(), "fallback@example.test");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_refresh_is_idempotent_and_keeps_ids() {
        let once = merge_contacts(vec![], vec![contact("u1", "a@example.test")]);
        assert_eq!(once.len(), 1);
        let id = once[0].id;
        let mut updated = contact("u1", "a@example.test");
        updated.display_name = "Renamed".into();
        let twice = merge_contacts(once, vec![updated, contact("u2", "b@example.test")]);
        assert_eq!(twice.len(), 2);
        assert_eq!(twice.iter().find(|c| c.source_uid == "u1").unwrap().id, id);
        assert_eq!(
            twice.iter().find(|c| c.source_uid == "u1").unwrap().display_name,
            "Renamed"
        );
    }

    #[test]
    fn merge_bridges_thunderbird_and_phone_by_email() {
        let tb = {
            let mut c = contact("tb-uid-1", "same@example.test");
            c.display_name = "Same Person".into();
            c.phones = vec!["+1 111".into()];
            c
        };
        let existing = merge_contacts(vec![], vec![tb]);
        let phone = {
            let mut c = contact("", "SAME@example.test");
            c.device_id = Some(4242);
            c.display_name = "Same Person".into();
            c
        };
        let merged = merge_contacts(existing, vec![phone]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].source_uid, "tb-uid-1");
        assert_eq!(merged[0].device_id, Some(4242));
        assert_eq!(merged[0].phones.iter().map(|e| e.value.as_str()).collect::<Vec<_>>(), vec!["+1 111"]);
    }

    #[test]
    fn write_thunderbird_upserts_adds_and_preserves_unknown_cards() {
        let dir = std::env::temp_dir().join(format!("iphonemagic-contacts-write-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let book = dir.join("abook.sqlite");
        {
            let conn = Connection::open(&book).unwrap();
            conn.execute_batch(
                "CREATE TABLE properties (card TEXT, name TEXT, value TEXT);\n                 CREATE TABLE lists (uid TEXT, name TEXT, nickName TEXT, description TEXT);\n                 CREATE TABLE list_cards (list TEXT, card TEXT);",
            )
            .unwrap();
            conn.execute("INSERT INTO properties VALUES ('card-1', 'DisplayName', 'Old Name')", []).unwrap();
            conn.execute("INSERT INTO properties VALUES ('card-keep', 'DisplayName', 'Not In Workspace')", []).unwrap();
        }
        let mut updated = contact("card-1", "new@example.test");
        updated.display_name = "New Name".into();
        let mut manual = contact("", "manual@example.test");
        manual.display_name = "Manual Person".into();
        let mut workspace = vec![updated, manual];
        let (written, backup) = write_thunderbird_book(&book, &mut workspace).unwrap();
        assert_eq!(written, 2);
        assert!(backup.exists());
        assert!(!workspace[1].source_uid.is_empty());

        let back = read_thunderbird_book(&book).unwrap();
        assert_eq!(back.len(), 3); // card-1 updated, manual added, card-keep preserved
        let renamed = back.iter().find(|c| c.source_uid == "card-1").unwrap();
        assert_eq!(renamed.display_name, "New Name");
        assert_eq!(renamed.primary_email(), "new@example.test");
        assert!(back.iter().any(|c| c.source_uid == "card-keep"));
        assert!(back.iter().any(|c| c.display_name == "Manual Person"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn thunderbird_argv0_matching() {
        assert!(is_thunderbird_argv0("/usr/lib/thunderbird/thunderbird"));
        assert!(is_thunderbird_argv0("/usr/lib/thunderbird/thunderbird-bin"));
        assert!(is_thunderbird_argv0("/app/bin/org.mozilla.Thunderbird"));
        assert!(!is_thunderbird_argv0("/usr/bin/iphonemagic"));
        assert!(!is_thunderbird_argv0("/usr/bin/firefox"));
    }

    #[test]
    fn manual_mode_merges_email_matches_but_not_name_only() {
        // Same name + same email (+ a shared phone): strong match
        // merges, duplicate email/phone entries are skipped once.
        let mut existing_c = contact("tb-1", "john@example.test");
        existing_c.display_name = "John Minson".into();
        existing_c.phones = vec!["+64 111".into()];
        let mut incoming = contact("", "JOHN@example.test");
        incoming.display_name = "John Minson".into();
        incoming.device_id = Some(42);
        incoming.phones = vec!["+64 111".into(), "+64 222".into()];
        let merged = merge_contacts_mode(
            vec![existing_c],
            vec![incoming],
            MergeMode::Manual,
        );
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].emails.len(), 1); // duplicate skipped
        assert_eq!(merged[0].phones.len(), 2); // shared skipped, new kept
        assert_eq!(merged[0].device_id, Some(42));

        // Name-only (no shared email/phone/uid): stays separate.
        let mut name_only = contact("tb-2", "other@example.test");
        name_only.display_name = "John Minson".into();
        let merged = merge_contacts_mode(
            merged,
            vec![name_only],
            MergeMode::Manual,
        );
        assert_eq!(merged.len(), 2);

        // Auto mode merges the name tier too.
        let auto = merge_contacts_mode(
            merged,
            vec![contact("tb-2", "other@example.test")],
            MergeMode::Auto,
        );
        assert_eq!(auto.len(), 2); // tb-2 + john@example.test records only
    }

    #[test]
    fn review_choices_keep_existing_and_separate() {
        let mut existing_c = contact("tb-1", "john@example.test");
        existing_c.display_name = "John Minson".into();
        existing_c.organization = "Old Org".into();
        let mut incoming = contact("", "john@example.test");
        incoming.display_name = "John Minson".into();
        incoming.organization = "New Org".into();
        incoming.phones = vec!["+64 999".into()];

        // Default (undecided strong): merge incoming-wins.
        let merged = merge_with_review(vec![existing_c.clone()], vec![incoming.clone()], &HashMap::new());
        assert_eq!(merged[0].organization, "New Org");

        // Keep workspace scalars, still union the new phone.
        let key = merge_decision_key(&incoming);
        let mut decisions = HashMap::new();
        decisions.insert(key.clone(), 1u8);
        let kept = merge_with_review(vec![existing_c.clone()], vec![incoming.clone()], &decisions);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].organization, "Old Org");
        assert_eq!(kept[0].phones.iter().map(|e| e.value.as_str()).collect::<Vec<_>>(), vec!["+64 999"]);

        // Keep separate: two records.
        decisions.insert(key, 2u8);
        let separate = merge_with_review(vec![existing_c], vec![incoming], &decisions);
        assert_eq!(separate.len(), 2);
    }

    #[test]
    fn review_pairs_classify_conflicts_and_probable() {
        let mut existing_c = contact("tb-1", "john@example.test");
        existing_c.display_name = "John Minson".into();
        existing_c.organization = "Old Org".into();
        let mut conflict = contact("", "john@example.test");
        conflict.display_name = "John Minson".into();
        conflict.organization = "New Org".into();
        let mut probable_src = contact("tb-9", "unrelated@example.test");
        probable_src.display_name = "John Minson".into();
        probable_src.organization = "Old Org".into();

        let pairs = find_review_pairs(
            std::slice::from_ref(&existing_c),
            &[conflict, probable_src],
        );
        assert_eq!(pairs.len(), 2);
        let strong = pairs.iter().find(|p| p.strong).unwrap();
        assert!(strong.differing.contains(&"organization".to_string()));
        let probable = pairs.iter().find(|p| !p.strong).unwrap();
        assert_eq!(probable.differing, vec!["name match only".to_string()]);
    }

    #[test]
    fn workspace_and_vcard_roundtrip() {
        let dir = std::env::temp_dir().join(format!("iphonemagic-contacts-ws-{}", std::process::id()));
        let mut c = contact("u9", "round@example.test");
        c.display_name = "Round Trip".into();
        c.phones = vec!["+1 555 0199".into()];
        save_workspace(&dir, std::slice::from_ref(&c)).unwrap();
        assert_eq!(load_workspace(&dir).unwrap(), vec![c.clone()]);
        let vcf = contacts_to_vcard(&[c]);
        assert!(vcf.contains("FN:Round Trip"));
        assert!(vcf.contains("EMAIL;TYPE=other:round@example.test"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
