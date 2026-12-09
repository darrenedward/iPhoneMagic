//! # Live contacts sync with the iPhone (`com.apple.mobilesync`)
//!
//! The DL*/SD* device-link protocol used by iTunes to sync the
//! Contacts data class — read all records, and push additions/updates
//! in ProcessChanges batches with identifier remapping. Adapted from
//! iPhoneMagic's verified client (Apache-2.0, `iphonemagic/src/
//! mobilesync`, itself mirroring libimobiledevice's mobilesync.c and
//! a verified wire trace) to this crate's `contacts::Contact` model.
//! Transport is a private `idevice` usbmuxd provider connection, the
//! same pattern rustunes uses for music sync; anchors persist per
//! device in the state dir after a complete successful session only.
//!
//! Record shape: a contact is one root record with scalar keys; every
//! phone/email is a separate child record whose `contact` key
//! back-references its parent by id string. Address/URL children
//! are read into the workspace (single-line display form) but not
//! pushed back yet — updates leave them untouched on the device.

use anyhow::{Context, Result};
use idevice::provider::IdeviceProvider;
use idevice::services::lockdown::LockdownClient;
use idevice::usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection};
use idevice::{Idevice, IdeviceService};
use plist::Value;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::contacts::{Contact, ContactEntry};

pub const DATA_CLASS_CONTACTS: &str = "com.apple.Contacts";
const EMPTY_PARAMETER_STRING: &str = "___EmptyParameterString___";
/// Computer-side Contacts data-class version (verified handshake).
const CONTACTS_DATA_CLASS_VERSION: u64 = 106;
const TETHERED_SYNC_DOMAIN: &str = "com.apple.mobile.tethered_sync";
const LABEL: &str = "iPhoneMagic";

const ENTITY_KEY: &str = "com.apple.syncservices.RecordEntityName";
const ENTITY_KEY_LEGACY: &str = "RecordEntityName";
const ENTITY_CONTACT: &str = "com.apple.contacts.Contact";
const ENTITY_PHONE: &str = "com.apple.contacts.Phone Number";
const ENTITY_EMAIL: &str = "com.apple.contacts.Email Address";

// ---------------------------------------------------------------------
// Device link (usbmuxd provider + lockdown session)
// ---------------------------------------------------------------------

struct DeviceLink {
    provider: idevice::provider::UsbmuxdProvider,
    udid: String,
}

async fn find_device(udid_hint: Option<&str>) -> Result<DeviceLink> {
    let addr = UsbmuxdAddr::default();
    let mut mux = UsbmuxdConnection::default().await?;
    let devs = mux.get_devices().await?;
    let dev = devs
        .into_iter()
        .find(|d| {
            matches!(d.connection_type, Connection::Usb)
                && udid_hint.is_none_or(|u| d.udid == u)
        })
        .ok_or_else(|| anyhow::anyhow!("no USB iPhone found (is the phone plugged in and trusted?)"))?;
    let udid = dev.udid.clone();
    let provider = dev.to_provider(addr, LABEL);
    Ok(DeviceLink { provider, udid })
}

async fn lockdown_with_session(link: &DeviceLink) -> Result<(LockdownClient, bool)> {
    let mut client = LockdownClient::connect(&link.provider).await?;
    let legacy = client
        .start_session(&link.provider.get_pairing_file().await?)
        .await?;
    Ok((client, legacy))
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Boolean(b) => *b,
        Value::Integer(i) => i.as_signed().unwrap_or(0) != 0,
        Value::String(s) => s.eq_ignore_ascii_case("true") || s == "1",
        _ => false,
    }
}

/// Is Contacts tethered sync permitted on the device? A missing
/// lockdown domain counts as disabled (the device default).
async fn tethered_sync_enabled(link: &DeviceLink) -> Result<bool> {
    let (mut lockdown, _) = lockdown_with_session(link).await?;
    let domain = match lockdown
        .get_value(None, Some(TETHERED_SYNC_DOMAIN))
        .await
    {
        Ok(v) => v,
        Err(e) => {
            eprintln!("mobilesync: tethered_sync lookup failed ({e}); treating as disabled");
            Value::Dictionary(plist::Dictionary::new())
        }
    };
    let Some(contacts) = domain.as_dictionary().and_then(|d| d.get("Contacts")) else {
        return Ok(false);
    };
    let disabled = contacts
        .as_dictionary()
        .and_then(|d| d.get("DisableTethered"))
        .map(truthy)
        .unwrap_or(true);
    Ok(!disabled)
}

/// Enable Contacts tethered sync on the device if needed (a small
/// persisted lockdown value; the reference app does the same before
/// both reads and writes, without it MobileSync can return empty).
async fn ensure_tethered_sync(link: &DeviceLink) -> Result<()> {
    if tethered_sync_enabled(link).await? {
        return Ok(());
    }
    eprintln!("mobilesync: enabling Contacts tethered sync on the device ...");
    let (mut lockdown, _) = lockdown_with_session(link).await?;
    let mut contacts = plist::Dictionary::new();
    contacts.insert("DisableTethered".into(), Value::Boolean(false));
    // Value the verified reference traces use; treated as a label.
    contacts.insert("SyncingOS".into(), Value::from("Windows"));
    lockdown
        .set_value("Contacts", Value::Dictionary(contacts), Some(TETHERED_SYNC_DOMAIN))
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------
// Anchors (persisted per device, only after a successful session)
// ---------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize, Serialize)]
struct AnchorState {
    device_anchor: Option<String>,
    computer_anchor: String,
}

fn anchor_state_path(state_dir: &Path, udid: &str) -> PathBuf {
    let safe: String = udid
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    state_dir.join(format!("contacts-sync-{safe}.json"))
}

/// Timestamp-style computer anchor seed: "YYYY-MM-DD HH:MM:SS +0000".
fn default_computer_anchor() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02} {:02}-{:02}-{:02} +0000",
        y, m, d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Howard Hinnant's civil-from-days (days since 1970-01-01 -> y/m/d).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 36_524 - doe / 36_524) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn valid_computer_anchor(value: &str) -> bool {
    let t = value.trim();
    t.len() >= 20
        && (t.as_bytes().get(4) == Some(&b'-')
            || t.as_bytes().first().is_some_and(u8::is_ascii_alphabetic))
}

fn load_anchor_state(link: &DeviceLink, state_dir: &Path) -> (AnchorState, PathBuf) {
    let path = anchor_state_path(state_dir, &link.udid);
    let state = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<AnchorState>(&b).ok())
        .filter(|s| valid_computer_anchor(&s.computer_anchor))
        .unwrap_or_else(|| AnchorState {
            device_anchor: None,
            computer_anchor: default_computer_anchor(),
        });
    (state, path)
}

fn persist_anchor_state(path: &Path, state: &AnchorState) {
    let result = (|| -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(state)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    })();
    if let Err(e) = result {
        eprintln!("warn: could not persist contacts sync anchor: {e}");
    }
}

// ---------------------------------------------------------------------
// Wire protocol (DL*/SD* messages are plists in 4-byte BE frames)
// ---------------------------------------------------------------------

fn arr_str(v: &Value, i: usize) -> Option<&str> {
    v.as_array()?.get(i)?.as_string()
}

fn arr_bool(v: &Value, i: usize) -> bool {
    v.as_array()
        .and_then(|a| a.get(i))
        .and_then(Value::as_boolean)
        .unwrap_or(false)
}

pub struct SessionAccepted {
    pub device_anchor: Option<String>,
    pub computer_anchor: Option<String>,
}

enum StartOutcome {
    Accepted(SessionAccepted),
    Refused(String),
    Cancelled(String),
}

struct Client {
    idevice: Idevice,
}

impl Client {
    async fn connect(link: &DeviceLink) -> Result<Self> {
        let (mut lockdown, legacy) = lockdown_with_session(link).await?;
        let (port, ssl) = lockdown
            .start_service("com.apple.mobilesync")
            .await
            .map_err(|e| anyhow::anyhow!("lockdown could not start com.apple.mobilesync: {e}"))?;
        let mut idevice = link.provider.connect(port).await?;
        if ssl {
            let pairing = link.provider.get_pairing_file().await?;
            idevice.start_session(&pairing, legacy).await?;
        }
        Ok(Self { idevice })
    }

    async fn send(&mut self, v: Value) -> Result<()> {
        let mut body = Vec::new();
        plist::to_writer_binary(&mut body, &v)?;
        let mut frame = (body.len() as u32).to_be_bytes().to_vec();
        frame.extend_from_slice(&body);
        Ok(self.idevice.send_raw(&frame).await?)
    }

    async fn recv(&mut self) -> Result<Value> {
        let hdr = self.idevice.read_raw(4).await?;
        let len = u32::from_be_bytes(
            hdr.try_into()
                .map_err(|_| anyhow::anyhow!("short mobilesync frame header"))?,
        ) as usize;
        let body = self.idevice.read_raw(len).await?;
        Ok(plist::from_bytes(&body)?)
    }

    async fn version_exchange(&mut self) -> Result<()> {
        let msg = self.recv().await?;
        if arr_str(&msg, 0) != Some("DLMessageVersionExchange") {
            anyhow::bail!("expected DLMessageVersionExchange, got {:?}: {msg:?}", arr_str(&msg, 0));
        }
        self.send(Value::Array(vec![
            Value::from("DLMessageVersionExchange"),
            Value::from("DLVersionsOk"),
            Value::from(400u64),
        ]))
        .await?;
        let ready = self.recv().await?;
        if arr_str(&ready, 0) != Some("DLMessageDeviceReady") {
            anyhow::bail!("expected DLMessageDeviceReady, got {:?}: {ready:?}", arr_str(&ready, 0));
        }
        Ok(())
    }

    async fn start_session(
        &mut self,
        device_anchor: Option<&str>,
        computer_anchor: &str,
    ) -> Result<StartOutcome> {
        self.send(Value::Array(vec![
            Value::from("SDMessageSyncDataClassWithDevice"),
            Value::from(DATA_CLASS_CONTACTS),
            Value::from(device_anchor.unwrap_or("---")),
            Value::from(computer_anchor),
            Value::from(CONTACTS_DATA_CLASS_VERSION),
            Value::from(EMPTY_PARAMETER_STRING),
        ]))
        .await?;
        let msg = self.recv().await?;
        match arr_str(&msg, 0).unwrap_or_default() {
            "SDMessageSyncDataClassWithComputer" => Ok(StartOutcome::Accepted(SessionAccepted {
                device_anchor: arr_str(&msg, 2).map(str::to_string),
                computer_anchor: arr_str(&msg, 3).map(str::to_string),
            })),
            "SDMessageRefuseToSyncDataClassWithComputer" => {
                Ok(StartOutcome::Refused(arr_str(&msg, 2).unwrap_or("").to_string()))
            }
            "SDMessageCancelSession" => {
                Ok(StartOutcome::Cancelled(arr_str(&msg, 2).unwrap_or("").to_string()))
            }
            other => anyhow::bail!("unexpected session response {other:?}: {msg:?}"),
        }
    }

    async fn read_all_records(
        &mut self,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(Vec<(String, Value)>, u64)> {
        self.send(Value::Array(vec![
            Value::from("SDMessageGetAllRecordsFromDevice"),
            Value::from(DATA_CLASS_CONTACTS),
        ]))
        .await?;
        let mut all = Vec::new();
        let mut last_id: u64 = 0;
        loop {
            if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
                anyhow::bail!("cancelled by user");
            }
            let msg = self.recv().await?;
            match arr_str(&msg, 0) {
                Some("SDMessageProcessChanges") | Some("SDMessageProcessChangesFromDevice") => {}
                Some("SDMessageCancelSession") => {
                    anyhow::bail!("device cancelled session: {}", arr_str(&msg, 2).unwrap_or(""))
                }
                other => anyhow::bail!("unexpected changes response {other:?}"),
            }
            if let Some(entities) = msg
                .as_array()
                .and_then(|a| a.get(2))
                .and_then(Value::as_dictionary)
            {
                for (id, v) in entities {
                    if let Ok(n) = id.parse::<u64>() {
                        last_id = last_id.max(n);
                    }
                    all.push((id.clone(), v.clone()));
                }
            }
            let has_more = arr_bool(&msg, 3);
            self.send(Value::Array(vec![
                Value::from("SDMessageAcknowledgeChangesFromDevice"),
                Value::from(DATA_CLASS_CONTACTS),
            ]))
            .await?;
            if !has_more {
                break;
            }
        }
        Ok((all, last_id))
    }

    async fn end_read_phase(&mut self) -> Result<()> {
        let msg = self.recv().await?;
        if arr_str(&msg, 0) != Some("SDMessageDeviceReadyToReceiveChanges") {
            anyhow::bail!("expected SDMessageDeviceReadyToReceiveChanges, got {:?}", arr_str(&msg, 0));
        }
        self.send(Value::Array(vec![
            Value::from("DLMessagePing"),
            Value::from("Preparing to get changes for device"),
        ]))
        .await?;
        Ok(())
    }

    async fn send_changes(&mut self, entities: &[(String, Value)], more: bool) -> Result<Value> {
        let mut dict = plist::Dictionary::new();
        for (id, v) in entities {
            dict.insert(id.clone(), v.clone());
        }
        self.send(Value::Array(vec![
            Value::from("SDMessageProcessChanges"),
            Value::from(DATA_CLASS_CONTACTS),
            Value::Dictionary(dict),
            Value::from(more),
            Value::from(EMPTY_PARAMETER_STRING),
        ]))
        .await?;
        let msg = self.recv().await?;
        if arr_str(&msg, 0) != Some("SDMessageRemapRecordIdentifiers") {
            anyhow::bail!("expected SDMessageRemapRecordIdentifiers, got {:?}: {msg:?}", arr_str(&msg, 0));
        }
        Ok(msg
            .as_array()
            .and_then(|a| a.get(2))
            .cloned()
            .unwrap_or(Value::String(EMPTY_PARAMETER_STRING.into())))
    }

    async fn finish(&mut self) -> Result<()> {
        self.send(Value::Array(vec![
            Value::from("SDMessageFinishSessionOnDevice"),
            Value::from(DATA_CLASS_CONTACTS),
        ]))
        .await?;
        let msg = self.recv().await?;
        if arr_str(&msg, 0) != Some("SDMessageDeviceFinishedSession") {
            anyhow::bail!("expected SDMessageDeviceFinishedSession, got {:?}", arr_str(&msg, 0));
        }
        self.send(Value::Array(vec![
            Value::from("DLMessageDisconnect"),
            Value::from("All done, thanks for the memories"),
        ]))
        .await?;
        Ok(())
    }
}

async fn open_session(
    link: &DeviceLink,
    device_anchor: Option<&str>,
    computer_anchor: &str,
) -> Result<(Client, SessionAccepted)> {
    let mut client = Client::connect(link).await?;
    client.version_exchange().await?;
    match client.start_session(device_anchor, computer_anchor).await? {
        StartOutcome::Accepted(a) => Ok((client, a)),
        StartOutcome::Refused(r) => anyhow::bail!("device refused to sync Contacts: {r}"),
        StartOutcome::Cancelled(c) => anyhow::bail!("device cancelled the sync session: {c}"),
    }
}

fn updated_anchors(accepted: &SessionAccepted, previous: &AnchorState) -> AnchorState {
    AnchorState {
        device_anchor: accepted.device_anchor.clone(),
        computer_anchor: accepted
            .computer_anchor
            .clone()
            .unwrap_or_else(|| previous.computer_anchor.clone()),
    }
}

// ---------------------------------------------------------------------
// Record mapping (device plists <-> workspace Contact)
// ---------------------------------------------------------------------

fn entity_of(d: &plist::Dictionary) -> Option<&str> {
    d.get(ENTITY_KEY)
        .or_else(|| d.get(ENTITY_KEY_LEGACY))
        .and_then(Value::as_string)
}

fn root_id(id: &str) -> i64 {
    id.split('/').next().unwrap_or("0").parse().unwrap_or(0)
}

fn str_of(d: &plist::Dictionary, k: &str) -> String {
    d.get(k).and_then(Value::as_string).unwrap_or_default().to_string()
}

fn child_label(d: &plist::Dictionary) -> String {
    d.get("type")
        .or_else(|| d.get("label"))
        .and_then(Value::as_string)
        .unwrap_or_default()
        .to_string()
}

/// Device labels come plain lowercase ("mobile") or wrapped
/// `_$!<Mobile>!$_`; normalize to display form.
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
        "home fax" => "Home Fax".into(),
        "work fax" => "Work Fax".into(),
        "pager" => "Pager".into(),
        "icloud" => "iCloud".into(),
        "other" | "" => "Other".into(),
        other => {
            let mut cs = other.chars();
            cs.next()
                .map(|f| f.to_uppercase().collect::<String>() + cs.as_str())
                .unwrap_or_else(|| "Other".into())
        }
    }
}

/// Display label -> plain lowercase form the device accepts.
fn encode_label(label: &str) -> String {
    let inner = label
        .strip_prefix("_$!<")
        .and_then(|s| s.strip_suffix(">!$_"))
        .unwrap_or(label);
    inner.trim().to_ascii_lowercase()
}

/// Address child records spread one address over six keys; join
/// the non-empty parts into one display line.
fn join_address_parts(d: &plist::Dictionary) -> String {
    let zip = ["zip", "postal code"]
        .iter()
        .map(|k| str_of(d, k))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    ["street", "street 2", "city", "state"]
        .iter()
        .map(|k| str_of(d, k))
        .chain([zip, str_of(d, "country")])
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Two-pass decode: root contacts own the ids, then email/phone
/// children attach by their `contact` back-reference. Root scalar
/// fields beyond the editor's model are preserved in `extra_scalars`.
pub fn contacts_from_records(records: &[(String, Value)]) -> Vec<Contact> {
    let mut by_id: Vec<Contact> = Vec::new();
    let mut index: HashMap<i64, usize> = HashMap::new();
    for (id, rec) in records {
        let Some(d) = rec.as_dictionary() else { continue };
        let Some(entity) = entity_of(d) else { continue };
        if !entity.to_ascii_lowercase().ends_with("contacts.contact") {
            continue;
        }
        let root = root_id(id);
        let mut c = Contact {
            device_id: Some(root),
            ..Default::default()
        };
        for (k, v) in d {
            if k == ENTITY_KEY || k == ENTITY_KEY_LEGACY {
                continue;
            }
            let Some(s) = v.as_string() else { continue };
            match k.as_str() {
                "first name" => c.first_name = s.to_string(),
                "last name" => c.last_name = s.to_string(),
                "organization" => c.organization = s.to_string(),
                "note" => c.note = s.to_string(),
                _ => {
                    c.extra_scalars.insert(k.clone(), s.to_string());
                }
            }
        }
        c.display_name = display_name_for(&c);
        index.insert(root, by_id.len());
        by_id.push(c);
    }
    for (_id, rec) in records {
        let Some(d) = rec.as_dictionary() else { continue };
        let Some(entity) = entity_of(d) else { continue };
        let lower = entity.to_ascii_lowercase();
        let is_email = lower.ends_with("email address");
        let is_phone = lower.ends_with("phone number");
        let is_address = lower.ends_with("street address");
        let is_url = lower.ends_with("url");
        if !is_email && !is_phone && !is_address && !is_url {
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
        let Some(&i) = index.get(&root_id(parent)) else { continue };
        let value = if is_address {
            join_address_parts(d)
        } else {
            str_of(d, "value")
        };
        if value.is_empty() {
            continue;
        }
        if is_email {
            by_id[i].emails.push(ContactEntry { label: decode_label(&child_label(d)), value });
        } else if is_phone {
            by_id[i].phones.push(ContactEntry { label: decode_label(&child_label(d)), value });
        } else if is_address {
            by_id[i].addresses.push(value);
        } else {
            by_id[i].urls.push(value);
        }
    }
    by_id
}

fn display_name_for(c: &Contact) -> String {
    let joined = format!("{} {}", c.first_name, c.last_name).trim().to_string();
    if !joined.is_empty() {
        joined
    } else {
        c.organization.clone()
    }
}

struct ChangesBatch {
    entities: Vec<(String, Value)>,
    more: bool,
}

fn put(d: &mut plist::Dictionary, k: &str, v: &str) {
    if !v.is_empty() {
        d.insert(k.into(), Value::from(v));
    }
}

fn contact_plist(c: &Contact, include_empty: bool) -> Value {
    let mut d = plist::Dictionary::new();
    d.insert(ENTITY_KEY.into(), Value::from(ENTITY_CONTACT));
    let as_company = c.first_name.trim().is_empty() && c.last_name.trim().is_empty();
    d.insert(
        "display as company".into(),
        Value::from(if as_company { "company" } else { "person" }),
    );
    for (key, value) in [
        ("first name", &c.first_name),
        ("last name", &c.last_name),
        ("organization", &c.organization),
        ("note", &c.note),
    ] {
        if include_empty {
            d.insert(key.into(), Value::from(value.as_str()));
        } else {
            put(&mut d, key, value);
        }
    }
    for (k, v) in &c.extra_scalars {
        d.insert(k.clone(), Value::from(v.as_str()));
    }
    Value::Dictionary(d)
}

fn child_plist(entity: &str, value: &str, parent_id: &str, label: &str) -> Value {
    let mut d = plist::Dictionary::new();
    d.insert(ENTITY_KEY.into(), Value::from(entity));
    d.insert("contact".into(), Value::Array(vec![Value::from(parent_id)]));
    d.insert("type".into(), Value::from(encode_label(label)));
    d.insert("value".into(), Value::from(value));
    Value::Dictionary(d)
}

fn normalized_value(v: &str) -> String {
    v.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// Existing device children of one contact, by kind ("email"/"phone").
fn existing_children(records: &[(String, Value)], contact_id: i64) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for (id, rec) in records {
        let Some(d) = rec.as_dictionary() else { continue };
        let Some(entity) = entity_of(d) else { continue };
        let lower = entity.to_ascii_lowercase();
        let kind = if lower.ends_with("email address") {
            "email"
        } else if lower.ends_with("phone number") {
            "phone"
        } else {
            continue;
        };
        let Some(parent) = d
            .get("contact")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_string)
        else {
            continue;
        };
        if root_id(parent) == contact_id {
            out.push((id.clone(), kind.to_string(), str_of(d, "value")));
        }
    }
    out
}

/// Build ProcessChanges batches. Returns (batches, added temp-id ->
/// workspace contact id pairs) so the caller can bind the device's
/// remapped ids back onto workspace records.
fn build_write_plan(
    added: &[Contact],
    updated: &[Contact],
    deleted: &[i64],
    temp_base: u64,
    records: &[(String, Value)],
) -> (Vec<ChangesBatch>, Vec<(String, u64)>) {
    let mut next_temp = temp_base;
    let mut delete_entities: Vec<(String, Value)> = Vec::new();
    let mut contact_entities: Vec<(String, Value)> = Vec::new();
    let mut child_entities: Vec<(String, Value)> = Vec::new();
    let mut added_temp: Vec<(String, u64)> = Vec::new();

    // Selective-delete form: entity id -> same id as string value.
    // Children first so none points at a removed root.
    for dev in deleted {
        let root = dev.to_string();
        let mut child_ids: Vec<String> = records
            .iter()
            .filter_map(|(rid, rec)| {
                if rid == &root {
                    return None;
                }
                let d = rec.as_dictionary()?;
                let parent = d
                    .get("contact")
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(Value::as_string)?;
                (root_id(parent) == *dev).then(|| rid.clone())
            })
            .collect();
        child_ids.sort();
        for rid in child_ids.into_iter().chain(std::iter::once(root.clone())) {
            delete_entities.push((rid.clone(), Value::String(rid)));
        }
    }

    for c in updated {
        let Some(dev) = c.device_id else { continue };
        contact_entities.push((dev.to_string(), contact_plist(c, true)));
        let existing = existing_children(records, dev);
        let mut used: HashSet<usize> = HashSet::new();
        let mut push_child = |kind: &str, entity: &str, value: &str, label: &str,
                              next_temp: &mut u64,
                              child_entities: &mut Vec<(String, Value)>| {
            let norm = normalized_value(value);
            let hit = existing
                .iter()
                .enumerate()
                .find(|(i, (_, k, v))| {
                    !used.contains(i) && k == kind && normalized_value(v) == norm
                })
                .or_else(|| {
                    existing
                        .iter()
                        .enumerate()
                        .find(|(i, (_, k, _))| !used.contains(i) && k == kind)
                });
            let id = match hit {
                Some((i, (cid, _, _))) => {
                    used.insert(i);
                    cid.clone()
                }
                None => {
                    let t = next_temp.to_string();
                    *next_temp += 1;
                    t
                }
            };
            child_entities.push((id.clone(), child_plist(entity, value, &dev.to_string(), label)));
        };
        for email in &c.emails {
            push_child("email", ENTITY_EMAIL, &email.value, &email.label, &mut next_temp, &mut child_entities);
        }
        for phone in &c.phones {
            push_child("phone", ENTITY_PHONE, &phone.value, &phone.label, &mut next_temp, &mut child_entities);
        }
    }

    for c in added {
        let temp = next_temp.to_string();
        next_temp += 1;
        added_temp.push((temp.clone(), c.id));
        contact_entities.push((temp.clone(), contact_plist(c, false)));
        for email in &c.emails {
            let t = next_temp.to_string();
            next_temp += 1;
            child_entities.push((t, child_plist(ENTITY_EMAIL, &email.value, &temp, &email.label)));
        }
        for phone in &c.phones {
            let t = next_temp.to_string();
            next_temp += 1;
            child_entities.push((t, child_plist(ENTITY_PHONE, &phone.value, &temp, &phone.label)));
        }
    }

    let mut batches = Vec::new();
    if !delete_entities.is_empty() {
        batches.push(ChangesBatch { entities: delete_entities, more: true });
    }
    if !contact_entities.is_empty() {
        batches.push(ChangesBatch { entities: contact_entities, more: true });
    }
    if !child_entities.is_empty() {
        batches.push(ChangesBatch { entities: child_entities, more: false });
    }
    batches.push(ChangesBatch { entities: Vec::new(), more: true });
    (batches, added_temp)
}

// ---------------------------------------------------------------------
// Public operations
// ---------------------------------------------------------------------

/// Read every contact from the iPhone (full pull; anchors persisted
/// after the successful session). Returns workspace-shaped contacts
/// with `device_id` set.
pub async fn read_phone_contacts(
    state_dir: &Path,
    udid_hint: Option<&str>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Vec<Contact>> {
    let link = find_device(udid_hint).await?;
    ensure_tethered_sync(&link)
        .await
        .context("enable tethered Contacts sync")?;
    let (anchors, anchor_path) = load_anchor_state(&link, state_dir);
    let (mut client, accepted) = open_session(
        &link,
        anchors.device_anchor.as_deref(),
        &anchors.computer_anchor,
    )
    .await
    .context("open the iPhone Contacts sync session")?;
    let (records, _last_id) = client.read_all_records(cancel).await?;
    client.end_read_phase().await?;
    client.send_changes(&[], true).await?;
    client.finish().await?;
    persist_anchor_state(&anchor_path, &updated_anchors(&accepted, &anchors));
    Ok(contacts_from_records(&records))
}

/// Push workspace additions/updates to the iPhone in one session:
/// reads the device first (validates update ids, bases temp ids above
/// the highest device id), sends root then child batches, finishes
/// cleanly, persists anchors. Returns (workspace id, device id)
/// assignments for newly added contacts. Deletions are never inferred
/// from a missing workspace record.
pub async fn push_workspace_contacts(
    state_dir: &Path,
    workspace: &[Contact],
    deleted_device_ids: &[i64],
    udid_hint: Option<&str>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Vec<(u64, i64)>> {
    let added: Vec<Contact> = workspace.iter().filter(|c| c.device_id.is_none()).cloned().collect();
    let updated: Vec<Contact> = workspace
        .iter()
        .filter(|c| c.device_id.is_some() && !deleted_device_ids.contains(&c.device_id.unwrap()))
        .cloned()
        .collect();
    if added.is_empty() && updated.is_empty() && deleted_device_ids.is_empty() {
        anyhow::bail!("nothing to push (workspace empty and no deletions requested)");
    }
    let link = find_device(udid_hint).await?;
    ensure_tethered_sync(&link)
        .await
        .context("enable tethered Contacts sync")?;
    let (anchors, anchor_path) = load_anchor_state(&link, state_dir);
    let (mut client, accepted) = open_session(
        &link,
        anchors.device_anchor.as_deref(),
        &anchors.computer_anchor,
    )
    .await
    .context("open the iPhone Contacts sync session")?;
    let (records, last_id) = client
        .read_all_records(cancel)
        .await
        .context("read current iPhone contacts before writing")?;
    let existing_ids: HashSet<i64> = contacts_from_records(&records)
        .iter()
        .filter_map(|c| c.device_id)
        .collect();
    for c in &updated {
        if let Some(dev) = c.device_id {
            if !existing_ids.contains(&dev) {
                anyhow::bail!(
                    "contact '{}' has iPhone id {dev} which no longer exists on the device; refresh from iPhone first",
                    c.display_name
                );
            }
        }
    }
    for dev in deleted_device_ids {
        if !existing_ids.contains(dev) {
            anyhow::bail!("deleted contact iPhone id {dev} does not exist on the device");
        }
    }
    client
        .end_read_phase()
        .await
        .context("finish the iPhone Contacts read phase")?;
    let (batches, added_temp) =
        build_write_plan(&added, &updated, deleted_device_ids, last_id + 100_000, &records);
    let mut assigned: Vec<(u64, i64)> = Vec::new();
    for (i, batch) in batches.iter().enumerate() {
        if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
            anyhow::bail!("cancelled by user");
        }
        let remap = client
            .send_changes(&batch.entities, batch.more)
            .await
            .with_context(|| format!("send iPhone Contacts write batch {}", i + 1))?;
        if let Some(d) = remap.as_dictionary() {
            for (temp, real) in d {
                if let (Some(wid), Some(real_id)) = (
                    added_temp.iter().find(|(t, _)| t == temp).map(|(_, id)| *id),
                    real.as_string().and_then(|s| s.parse::<i64>().ok()),
                ) {
                    assigned.push((wid, real_id));
                }
            }
        }
    }
    client
        .finish()
        .await
        .context("finish the iPhone Contacts write session")?;
    persist_anchor_state(&anchor_path, &updated_anchors(&accepted, &anchors));
    Ok(assigned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use plist::Dictionary;

    fn dict(entries: &[(&str, &str)]) -> Value {
        let mut d = Dictionary::new();
        for (k, v) in entries {
            d.insert(k.to_string(), Value::from(*v));
        }
        Value::Dictionary(d)
    }

    #[test]
    fn anchor_seed_is_valid() {
        let a = default_computer_anchor();
        assert!(valid_computer_anchor(&a), "{a}");
    }

    #[test]
    fn records_decode_root_and_children() {
        let records = vec![
            (
                "42".to_string(),
                dict(&[
                    (ENTITY_KEY, ENTITY_CONTACT),
                    ("first name", "Jane"),
                    ("last name", "Doe"),
                    ("organization", "ACME"),
                    ("job title", "Boss"),
                ]),
            ),
            (
                "7/42/0".to_string(),
                {
                    let mut d = Dictionary::new();
                    d.insert(ENTITY_KEY.into(), Value::from(ENTITY_EMAIL));
                    d.insert("contact".into(), Value::Array(vec![Value::from("42")]));
                    d.insert("value".into(), Value::from("jane@example.test"));
                    Value::Dictionary(d)
                },
            ),
        ];
        let contacts = contacts_from_records(&records);
        assert_eq!(contacts.len(), 1);
        let c = &contacts[0];
        assert_eq!(c.device_id, Some(42));
        assert_eq!(c.display_name, "Jane Doe");
        assert_eq!(c.emails.iter().map(|e| e.value.as_str()).collect::<Vec<_>>(), vec!["jane@example.test"]);
        assert_eq!(c.extra_scalars.get("job title").unwrap(), "Boss");
    }

    #[test]
    fn write_plan_assigns_temp_ids_for_added() {
        let mut c = Contact::default();
        c.id = 9;
        c.display_name = "New Person".into();
        c.emails = vec!["new@example.test".into()];
        let (batches, added_temp) =
            build_write_plan(std::slice::from_ref(&c), &[], &[], 500_000, &[]);
        assert_eq!(added_temp, vec![("500000".to_string(), 9)]);
        assert_eq!(batches.len(), 3); // roots, children, closing empty
        assert!(batches[1].entities.iter().any(|(_, v)| {
            v.as_dictionary()
                .and_then(|d| d.get("contact"))
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(Value::as_string)
                == Some("500000")
        }));
    }
}
