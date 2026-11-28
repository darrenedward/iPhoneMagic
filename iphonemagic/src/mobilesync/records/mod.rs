//! Map between mobilesync record plists and the crate's Contact model.
//!
//! Record shapes follow the verified trace in libimobiledevice issue #864:
//! a Contact is one record with scalar keys; every phone/email/url/address
//! is a SEPARATE child record whose "contact" key back-references its parent
//! by id string. Device ids look like "8247" (contact) or "3/8247/0" (child).

use std::collections::HashMap;

use crate::contacts::{
    Contact, Entry, Field, Kind, PROP_ADDRESS, PROP_EMAIL, PROP_PHONE, PROP_URL,
};
use plist::Value;
use serde::Deserialize;

pub struct ChangesBatch {
    pub entities: Vec<(String, Value)>,
    pub more: bool,
}

pub struct WritePlan {
    pub batches: Vec<ChangesBatch>,
}

#[derive(Deserialize, Default)]
pub struct ContactEdits {
    #[serde(default)]
    pub added: Vec<Contact>,
    #[serde(default)]
    pub updated: Vec<Contact>,
    #[serde(default)]
    pub deleted: Vec<i64>,
}

/// The entity-name key differs by iOS generation: the issue-#864-era trace
/// used plain `RecordEntityName`, live iOS records use the full SyncServices
/// key. Reads accept both; writes echo the device form.
const ENTITY_KEY: &str = "com.apple.syncservices.RecordEntityName";
const ENTITY_KEY_LEGACY: &str = "RecordEntityName";

fn entity_of(d: &plist::Dictionary) -> Option<&str> {
    d.get(ENTITY_KEY)
        .or_else(|| d.get(ENTITY_KEY_LEGACY))
        .and_then(Value::as_string)
}

fn is_contact_entity(lower: &str) -> bool {
    lower.ends_with("contacts.contact")
}

fn root_id(id: &str) -> i64 {
    id.split('/').next().unwrap_or("0").parse().unwrap_or(0)
}

/// Two-pass decode: contacts first (they own the ids), then children.
pub fn contacts_from_records(records: &[(String, Value)]) -> Vec<Contact> {
    let mut by_id: Vec<Contact> = Vec::new();
    let mut index: HashMap<i64, usize> = HashMap::new();

    for (id, rec) in records {
        let Some(d) = rec.as_dictionary() else {
            continue;
        };
        let Some(entity) = entity_of(d) else { continue };
        if !is_contact_entity(&entity.to_ascii_lowercase()) {
            continue;
        }
        let root = root_id(id);
        let mut c = blank_contact(root);
        for (k, v) in d {
            let Some(s) = v.as_string() else { continue };
            if !set_scalar(&mut c, k, s.to_string())
                && !s.is_empty()
                && k != ENTITY_KEY
                && k != ENTITY_KEY_LEGACY
            {
                c.extra_fields.push(Field {
                    name: k.clone(),
                    value: s.to_string(),
                });
            }
        }
        index.insert(root, by_id.len());
        by_id.push(c);
    }

    for (_id, rec) in records {
        let Some(d) = rec.as_dictionary() else {
            continue;
        };
        let Some(entity) = entity_of(d) else { continue };
        let lower = entity.to_ascii_lowercase();
        if is_contact_entity(&lower) {
            continue;
        }
        let Some(parent) = d
            .get("contact")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_string)
        else {
            continue;
        };
        let root = root_id(&parent);
        let Some(&i) = index.get(&root) else { continue };
        let (kind, property) = child_kind(&lower).unwrap_or((Kind::Other, 0));
        let value = if kind == Kind::Address {
            join_address(d)
        } else {
            str_of(d, "value")
        };
        by_id[i].entries.push(Entry {
            kind,
            property,
            label: label_of(d),
            value,
        });
    }

    by_id
}

fn blank_contact(id: i64) -> Contact {
    Contact {
        id,
        first: String::new(),
        last: String::new(),
        middle: String::new(),
        prefix: String::new(),
        suffix: String::new(),
        nickname: String::new(),
        organization: String::new(),
        department: String::new(),
        job_title: String::new(),
        birthday: String::new(),
        phonetic_first: String::new(),
        phonetic_middle: String::new(),
        phonetic_last: String::new(),
        note: String::new(),
        extra_fields: Vec::new(),
        entries: Vec::new(),
    }
}

/// Scalar plist key -> Contact field. Returns false for unknown keys so the
/// caller can preserve them in extra_fields. "display as company" is read
/// implicitly by display_name()'s fallback to organization.
fn set_scalar(c: &mut Contact, k: &str, v: String) -> bool {
    match k {
        "first name" => c.first = v,
        "middle name" => c.middle = v,
        "last name" => c.last = v,
        "prefix" => c.prefix = v,
        "suffix" => c.suffix = v,
        "nickname" => c.nickname = v,
        "organization" => c.organization = v,
        "department" => c.department = v,
        "job title" => c.job_title = v,
        "birthday" => c.birthday = v,
        "phonetic first name" => c.phonetic_first = v,
        "phonetic middle name" => c.phonetic_middle = v,
        "phonetic last name" => c.phonetic_last = v,
        "note" => c.note = v,
        "display as company" => {}
        _ => return false,
    }
    true
}

fn child_kind(lower_entity: &str) -> Option<(Kind, i64)> {
    if lower_entity.ends_with("phone number") {
        Some((Kind::Phone, PROP_PHONE))
    } else if lower_entity.ends_with("email address") {
        Some((Kind::Email, PROP_EMAIL))
    } else if lower_entity.ends_with("url") {
        Some((Kind::Url, PROP_URL))
    } else if lower_entity.ends_with("address") {
        Some((Kind::Address, PROP_ADDRESS))
    } else {
        None
    }
}

fn str_of(d: &plist::Dictionary, k: &str) -> String {
    d.get(k)
        .and_then(Value::as_string)
        .unwrap_or_default()
        .to_string()
}

fn label_of(d: &plist::Dictionary) -> String {
    let raw = d
        .get("type")
        .or_else(|| d.get("label"))
        .and_then(Value::as_string)
        .unwrap_or_default();
    decode_label(raw)
}

/// Device labels come as plain lowercase ("mobile") or the classic
/// `_$!<Mobile>!$_` wrapper; normalize to display form.
fn decode_label(raw: &str) -> String {
    let inner = raw
        .strip_prefix("_$!<")
        .and_then(|s| s.strip_suffix(">!$_"))
        .unwrap_or(raw);
    match inner.to_ascii_lowercase().as_str() {
        "mobile" | "cell" => "Mobile".into(),
        "iphone" => "iPhone".into(),
        "home" => "Home".into(),
        "work" => "Work".into(),
        "main" => "Main".into(),
        "home fax" => "Home FAX".into(),
        "work fax" => "Work FAX".into(),
        "pager" => "Pager".into(),
        "icloud" => "iCloud".into(),
        "other" | "" => "Other".into(),
        _ => {
            let mut cs = inner.chars();
            cs.next()
                .map(|f| f.to_uppercase().collect::<String>() + cs.as_str())
                .unwrap_or_else(|| "Other".into())
        }
    }
}

/// Inverse of decode_label: display form -> the plain lowercase the trace
/// showed the device accepting.
fn encode_label(label: &str) -> String {
    let inner = label
        .strip_prefix("_$!<")
        .and_then(|s| s.strip_suffix(">!$_"))
        .unwrap_or(label);
    match inner.to_ascii_lowercase().as_str() {
        "mobile" | "cell" => "mobile".into(),
        "iphone" => "iphone".into(),
        "home fax" => "home fax".into(),
        "work fax" => "work fax".into(),
        "other" => "other".into(),
        _ => inner.to_ascii_lowercase(),
    }
}

/// Address child records spread one address over six keys; join into the
/// labeled `st=...;city=...` string the Contact model (and CSV/vCard export)
/// uses. Only non-empty fields are emitted, so join/parse round-trips stably
/// regardless of which parts the device omitted.
fn join_address(d: &plist::Dictionary) -> String {
    let mut parts: Vec<String> = Vec::new();
    let zip = ["zip", "postal code"]
        .iter()
        .map(|k| str_of(d, k))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    for (k, v) in [
        ("st", str_of(d, "street")),
        ("st2", str_of(d, "street 2")),
        ("city", str_of(d, "city")),
        ("state", str_of(d, "state")),
        ("zip", zip),
        ("country", str_of(d, "country")),
    ] {
        if !v.is_empty() {
            parts.push(format!("{k}={v}"));
        }
    }
    parts.join(";")
}

/// Split a Contact-model address value back into the six mobilesync keys,
/// using the shared labeled/positional parser so any stored format works.
fn split_address(v: &str) -> Vec<String> {
    let a = crate::contacts::parse_address(v);
    vec![
        a[2].clone(), // street
        a[1].clone(), // street 2
        a[3].clone(), // city
        a[4].clone(), // state
        a[5].clone(), // zip
        a[6].clone(), // country
    ]
}

/// Build the ProcessChanges batches without a device snapshot. This remains
/// useful for protocol/unit tests and add-only callers. Live updates use
/// `build_write_plan_for_records` so existing child records can be updated.
pub fn build_write_plan(edits: &ContactEdits, temp_base: u64) -> anyhow::Result<WritePlan> {
    build_write_plan_for_records(edits, temp_base, &[])
}

/// Build the ProcessChanges batches against the raw records read from the
/// device. A Contact is a root record, while phone/email/address/URL values
/// are separate child records. Existing children keep their device ids on
/// update; a newly-added child gets a temporary id and is remapped by iOS.
pub fn build_write_plan_for_records(
    edits: &ContactEdits,
    temp_base: u64,
    records: &[(String, Value)],
) -> anyhow::Result<WritePlan> {
    let mut next_temp = temp_base;
    let mut delete_entities: Vec<(String, Value)> = Vec::new();
    let mut contact_entities: Vec<(String, Value)> = Vec::new();
    let mut child_entities: Vec<(String, Value)> = Vec::new();

    let existing_root_ids: std::collections::HashSet<i64> = records
        .iter()
        .filter_map(|(id, record)| {
            let d = record.as_dictionary()?;
            let entity = entity_of(d)?.to_ascii_lowercase();
            if is_contact_entity(&entity) && !id.contains('/') {
                id.parse().ok()
            } else {
                None
            }
        })
        .collect();

    for id in &edits.deleted {
        if !existing_root_ids.contains(id) {
            anyhow::bail!("deleted contact id {id} does not exist on the device");
        }
        let root = id.to_string();
        let mut child_ids: Vec<String> = records
            .iter()
            .filter_map(|(record_id, record)| {
                if record_id == &root {
                    return None;
                }
                let d = record.as_dictionary()?;
                let parent = d
                    .get("contact")
                    .and_then(Value::as_array)
                    .and_then(|values| values.first())
                    .and_then(Value::as_string)?;
                (root_id(parent) == *id).then(|| record_id.clone())
            })
            .collect();
        child_ids.sort();

        // MobileSync's selective-delete form is an entity dictionary entry
        // whose value is the same record identifier. Delete child records
        // first, then the Contact root, so no child points at a removed root.
        for record_id in child_ids.into_iter().chain(std::iter::once(root)) {
            delete_entities.push((record_id.clone(), Value::String(record_id)));
        }
    }

    for c in &edits.updated {
        contact_entities.push((c.id.to_string(), contact_plist(c, true)));
        let existing_children = child_records_for(records, c.id);
        let mut used_children = Vec::new();
        for entry in &c.entries {
            if entry.kind == Kind::Other {
                anyhow::bail!(
                    "cannot push '{}' entry of contact '{}' (kind not supported for writing)",
                    entry.label,
                    c.display_name()
                );
            }
            let existing = find_child_match(entry, &existing_children, &used_children);
            let id = if let Some((index, id)) = existing {
                used_children.push(index);
                id
            } else {
                let id = next_temp.to_string();
                next_temp += 1;
                id
            };
            let parent_id = c.id.to_string();
            child_entities.push((id, child_plist(entry, &parent_id)));
        }
    }

    for c in &edits.added {
        let temp = next_temp.to_string();
        next_temp += 1;
        contact_entities.push((temp.clone(), contact_plist(c, false)));
        for e in &c.entries {
            if e.kind == Kind::Other {
                anyhow::bail!(
                    "cannot push '{}' entry of contact '{}' (kind not supported for writing)",
                    e.label,
                    c.display_name()
                );
            }
            let child_temp = next_temp.to_string();
            next_temp += 1;
            child_entities.push((child_temp, child_plist(e, &temp)));
        }
    }

    let mut batches = Vec::new();
    if !delete_entities.is_empty() {
        batches.push(ChangesBatch {
            entities: delete_entities,
            more: true,
        });
    }
    if !contact_entities.is_empty() {
        batches.push(ChangesBatch {
            entities: contact_entities,
            more: true,
        });
    }
    if !child_entities.is_empty() {
        batches.push(ChangesBatch {
            entities: child_entities,
            more: false,
        });
    }
    // The verified closing dance ends with an empty more=true batch whose
    // remap comes back as the EMPTY marker string.
    batches.push(ChangesBatch {
        entities: Vec::new(),
        more: true,
    });
    Ok(WritePlan { batches })
}

#[derive(Clone)]
struct ExistingChild {
    id: String,
    kind: Kind,
    label: String,
    value: String,
}

fn child_records_for(records: &[(String, Value)], contact_id: i64) -> Vec<ExistingChild> {
    records
        .iter()
        .filter_map(|(id, record)| {
            let d = record.as_dictionary()?;
            let entity = entity_of(d)?.to_ascii_lowercase();
            let (kind, _) = child_kind(&entity)?;
            let parent = d
                .get("contact")
                .and_then(Value::as_array)
                .and_then(|values| values.first())
                .and_then(Value::as_string)?;
            if root_id(parent) != contact_id {
                return None;
            }
            let value = if kind == Kind::Address {
                join_address(d)
            } else {
                str_of(d, "value")
            };
            Some(ExistingChild {
                id: id.clone(),
                kind,
                label: label_of(d),
                value,
            })
        })
        .collect()
}

fn normalized_child_value(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn find_child_match(
    entry: &Entry,
    existing: &[ExistingChild],
    used: &[usize],
) -> Option<(usize, String)> {
    let label = entry.label.trim().to_ascii_lowercase();
    let value = normalized_child_value(&entry.value);
    let available = |index: usize| !used.contains(&index);
    existing
        .iter()
        .enumerate()
        .find(|(index, child)| {
            available(*index)
                && child.kind == entry.kind
                && child.label.trim().to_ascii_lowercase() == label
        })
        .or_else(|| {
            existing.iter().enumerate().find(|(index, child)| {
                available(*index)
                    && child.kind == entry.kind
                    && normalized_child_value(&child.value) == value
            })
        })
        .or_else(|| {
            existing
                .iter()
                .enumerate()
                .find(|(index, child)| available(*index) && child.kind == entry.kind)
        })
        .map(|(index, child)| (index, child.id.clone()))
}

fn contact_plist(c: &Contact, include_empty: bool) -> Value {
    let mut d = plist::Dictionary::new();
    d.insert(ENTITY_KEY.into(), Value::from("com.apple.contacts.Contact"));
    let as_company = c.first.trim().is_empty() && c.last.trim().is_empty();
    d.insert(
        "display as company".into(),
        Value::from(if as_company { "company" } else { "person" }),
    );
    for (key, value) in [
        ("first name", &c.first),
        ("middle name", &c.middle),
        ("last name", &c.last),
        ("prefix", &c.prefix),
        ("suffix", &c.suffix),
        ("nickname", &c.nickname),
        ("organization", &c.organization),
        ("department", &c.department),
        ("job title", &c.job_title),
        ("birthday", &c.birthday),
        ("phonetic first name", &c.phonetic_first),
        ("phonetic middle name", &c.phonetic_middle),
        ("phonetic last name", &c.phonetic_last),
        ("note", &c.note),
    ] {
        if include_empty {
            d.insert(key.into(), Value::from(value.as_str()));
        } else {
            put(&mut d, key, value);
        }
    }
    for f in &c.extra_fields {
        // vCard metadata such as VERSION/FN/UID belongs to the import
        // format, not to an iPhone Contacts root record. Sending those keys
        // can make iOS accept the ProcessChanges batches and then close the
        // session when it commits them. Keep the fields in Local, but only
        // write device-shaped extension fields back to the phone.
        let name = f.name.trim().to_ascii_lowercase();
        if matches!(name.as_str(), "company name" | "notes") {
            put(&mut d, &f.name, &f.value);
        }
    }
    Value::Dictionary(d)
}

fn child_plist(e: &Entry, parent_temp: &str) -> Value {
    let mut d = plist::Dictionary::new();
    d.insert(ENTITY_KEY.into(), Value::from(entity_name(e.kind)));
    d.insert(
        "contact".into(),
        Value::Array(vec![Value::from(parent_temp)]),
    );
    d.insert("type".into(), Value::from(encode_label(&e.label)));
    if e.kind == Kind::Address {
        let slots = split_address(&e.value);
        for (k, v) in [
            ("street", &slots[0]),
            ("street 2", &slots[1]),
            ("city", &slots[2]),
            ("state", &slots[3]),
            ("zip", &slots[4]),
            ("country", &slots[5]),
        ] {
            if !v.is_empty() {
                d.insert(k.into(), Value::from(v.as_str()));
            }
        }
    } else {
        d.insert("value".into(), Value::from(e.value.as_str()));
    }
    Value::Dictionary(d)
}

fn entity_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Phone => "com.apple.contacts.Phone Number",
        Kind::Email => "com.apple.contacts.Email Address",
        Kind::Url => "com.apple.contacts.URL",
        Kind::Address => "com.apple.contacts.Street Address",
        Kind::Other => "com.apple.contacts.Other",
    }
}

fn put(d: &mut plist::Dictionary, k: &str, v: &str) {
    if !v.is_empty() {
        d.insert(k.into(), Value::from(v));
    }
}

#[cfg(test)]
mod tests;
