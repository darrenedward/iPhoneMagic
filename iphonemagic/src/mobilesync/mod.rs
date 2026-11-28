//! Live com.apple.mobilesync client — the DL*/SD* device-link sync protocol
//! Xilisoft uses to read/write Contacts without a full backup.
//! Message shapes mirror libimobiledevice's mobilesync.c plus the verified
//! wire trace from libimobiledevice issue #864.

mod records;

use crate::contacts::Contact;
use crate::device::{self, DeviceLink};
use anyhow::Context;
use idevice::provider::IdeviceProvider;
use idevice::Idevice;
use plist::Value;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub use records::ContactEdits;
use records::{build_write_plan_for_records, contacts_from_records};

pub const DATA_CLASS_CONTACTS: &str = "com.apple.Contacts";
pub const EMPTY_PARAMETER_STRING: &str = "___EmptyParameterString___";

/// Computer-side Contacts data-class version (verified device handshake).
pub const CONTACTS_DATA_CLASS_VERSION: u64 = 106;

/// The device refuses tethered syncs unless lockdown's
/// com.apple.mobile.tethered_sync domain allows Contacts.
const TETHERED_SYNC_DOMAIN: &str = "com.apple.mobile.tethered_sync";

pub struct MobilesyncClient {
    idevice: Idevice,
}

pub struct SessionAccepted {
    pub sync_type: String,
    pub device_data_class_version: u64,
    pub device_anchor: Option<String>,
    pub computer_anchor: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct ContactAnchorState {
    device_anchor: Option<String>,
    computer_anchor: String,
}

pub enum StartOutcome {
    Accepted(SessionAccepted),
    Refused(String),
    Cancelled(String),
}

fn arr_str(v: &Value, i: usize) -> Option<&str> {
    v.as_array()?.get(i)?.as_string()
}

fn arr_u64(v: &Value, i: usize) -> Option<u64> {
    v.as_array()?.get(i)?.as_unsigned_integer()
}

fn arr_bool(v: &Value, i: usize) -> bool {
    v.as_array()
        .and_then(|a| a.get(i))
        .and_then(Value::as_boolean)
        .unwrap_or(false)
}

/// Timestamp-style computer anchor used by iTunes/Xilisoft's Contacts
/// MobileSync exchange. The device returns its own normalized computer anchor
/// after accepting a session; this value is only the first-session seed.
fn default_computer_anchor(_udid: &str) -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02} {:02}-{:02}-{:02} +0000",
        y,
        m,
        d,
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
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn valid_computer_anchor(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.len() >= 20
        && (trimmed.as_bytes().get(4) == Some(&b'-')
            || trimmed
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphabetic))
}

fn anchor_state_path(state_dir: &Path, udid: &str) -> PathBuf {
    let safe_udid: String = udid
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    state_dir.join(format!(".iphonemagic-contacts-sync-{safe_udid}.json"))
}

fn load_anchor_state(
    link: &DeviceLink,
    state_dir: Option<&Path>,
) -> (ContactAnchorState, Option<PathBuf>) {
    let Some(dir) = state_dir else {
        return (
            ContactAnchorState {
                device_anchor: None,
                computer_anchor: default_computer_anchor(&link.udid),
            },
            None,
        );
    };
    let path = anchor_state_path(dir, &link.udid);
    let state = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<ContactAnchorState>(&bytes).ok())
        .filter(|state| valid_computer_anchor(&state.computer_anchor))
        .unwrap_or_else(|| ContactAnchorState {
            device_anchor: None,
            computer_anchor: default_computer_anchor(&link.udid),
        });
    (state, Some(path))
}

fn persist_anchor_state(path: Option<&Path>, state: &ContactAnchorState, context: &str) {
    let Some(path) = path else { return };
    let result = (|| -> anyhow::Result<()> {
        let parent = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("anchor state has no parent directory"))?;
        std::fs::create_dir_all(parent)?;
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, serde_json::to_vec_pretty(state)?)?;
        std::fs::rename(temp, path)?;
        Ok(())
    })();
    if let Err(error) = result {
        eprintln!("warn: could not persist Contacts sync anchor ({context}): {error}");
    }
}

impl MobilesyncClient {
    pub async fn connect(link: &DeviceLink) -> anyhow::Result<Self> {
        let (mut lockdown, legacy) = device::lockdown_with_session(link).await?;
        let (port, ssl) = lockdown
            .start_service("com.apple.mobilesync")
            .await
            .map_err(|e| anyhow::anyhow!("lockdown could not start com.apple.mobilesync: {e}"))?;
        let mut idevice = link.provider.connect(port).await?;
        if ssl {
            // Lockdown's StartService response explicitly requires the
            // service socket to be upgraded with the pairing credentials.
            // Sending MobileSync frames over the plain socket produces the
            // misleading "no SSL session is active" error from newer iOS.
            let pairing = link.provider.get_pairing_file().await?;
            idevice.start_session(&pairing, legacy).await?;
        }
        Ok(Self { idevice })
    }

    // Idevice's plist helpers are crate-private, so we do the property-list
    // framing ourselves: 4-byte big-endian length + binary plist payload.
    async fn send(&mut self, v: Value) -> anyhow::Result<()> {
        let mut body = Vec::new();
        plist::to_writer_binary(&mut body, &v)?;
        let mut frame = (body.len() as u32).to_be_bytes().to_vec();
        frame.extend_from_slice(&body);
        Ok(self.idevice.send_raw(&frame).await?)
    }

    async fn recv(&mut self) -> anyhow::Result<Value> {
        let hdr = self.idevice.read_raw(4).await?;
        let len = u32::from_be_bytes(
            hdr.try_into()
                .map_err(|_| anyhow::anyhow!("short mobilesync frame header"))?,
        ) as usize;
        let body = self.idevice.read_raw(len).await?;
        Ok(plist::from_bytes(&body)?)
    }

    /// DLMessageVersionExchange handshake (host claims 400, like current
    /// libimobiledevice) followed by DLMessageDeviceReady.
    pub async fn version_exchange(&mut self) -> anyhow::Result<(u64, u64)> {
        let msg = self.recv().await?;
        match arr_str(&msg, 0) {
            Some("DLMessageVersionExchange") => {}
            other => anyhow::bail!("expected DLMessageVersionExchange, got {other:?}: {msg:?}"),
        }
        let dmaj = arr_u64(&msg, 1).unwrap_or(0);
        let dmin = arr_u64(&msg, 2).unwrap_or(0);
        self.send(Value::Array(vec![
            Value::from("DLMessageVersionExchange"),
            Value::from("DLVersionsOk"),
            Value::from(400u64),
        ]))
        .await?;
        let ready = self.recv().await?;
        match arr_str(&ready, 0) {
            Some("DLMessageDeviceReady") => {}
            other => anyhow::bail!("expected DLMessageDeviceReady, got {other:?}: {ready:?}"),
        }
        Ok((dmaj, dmin))
    }

    pub async fn start_session(
        &mut self,
        data_class: &str,
        computer_version: u64,
        device_anchor: Option<&str>,
        computer_anchor: &str,
    ) -> anyhow::Result<StartOutcome> {
        self.send(Value::Array(vec![
            Value::from("SDMessageSyncDataClassWithDevice"),
            Value::from(data_class),
            Value::from(device_anchor.unwrap_or("---")),
            Value::from(computer_anchor),
            Value::from(computer_version),
            Value::from(EMPTY_PARAMETER_STRING),
        ]))
        .await?;
        let msg = self.recv().await?;
        let response_type = arr_str(&msg, 0).unwrap_or_default().to_string();
        match response_type.as_str() {
            "SDMessageSyncDataClassWithComputer" => Ok(StartOutcome::Accepted(SessionAccepted {
                sync_type: arr_str(&msg, 4).unwrap_or("?").to_string(),
                device_data_class_version: arr_u64(&msg, 5).unwrap_or(0),
                device_anchor: arr_str(&msg, 2).map(str::to_string),
                computer_anchor: arr_str(&msg, 3).map(str::to_string),
            })),
            "SDMessageRefuseToSyncDataClassWithComputer" => Ok(StartOutcome::Refused(
                arr_str(&msg, 2).unwrap_or("").to_string(),
            )),
            "SDMessageCancelSession" => Ok(StartOutcome::Cancelled(
                arr_str(&msg, 2).unwrap_or("").to_string(),
            )),
            other => anyhow::bail!("unexpected session response {other:?}: {msg:?}"),
        }
    }

    /// GetAllRecordsFromDevice + changes loop with acknowledges until done.
    /// Returns the raw records (id, plist) and the highest numeric device
    /// record id seen — the base new temp ids must exceed.
    pub async fn read_all_records(
        &mut self,
        data_class: &str,
    ) -> anyhow::Result<(Vec<(String, Value)>, u64)> {
        self.send(Value::Array(vec![
            Value::from("SDMessageGetAllRecordsFromDevice"),
            Value::from(data_class),
        ]))
        .await?;
        let mut all = Vec::new();
        let mut last_id: u64 = 0;
        loop {
            let msg = self.recv().await?;
            match arr_str(&msg, 0) {
                // libimobiledevice treats the response name as opaque here;
                // current iOS uses SDMessageProcessChanges while older
                // versions used SDMessageProcessChangesFromDevice.
                Some("SDMessageProcessChanges") | Some("SDMessageProcessChangesFromDevice") => {}
                Some("SDMessageCancelSession") => anyhow::bail!(
                    "device cancelled session: {}",
                    arr_str(&msg, 2).unwrap_or("")
                ),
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
                Value::from(data_class),
            ]))
            .await?;
            if !has_more {
                break;
            }
        }
        Ok((all, last_id))
    }

    /// After the read loop the device announces the write phase; answer with
    /// the Ping iTunes sends here before pushing changes.
    pub async fn end_read_phase(&mut self, _data_class: &str) -> anyhow::Result<()> {
        let msg = self.recv().await?;
        match arr_str(&msg, 0) {
            Some("SDMessageDeviceReadyToReceiveChanges") => {}
            other => anyhow::bail!(
                "expected SDMessageDeviceReadyToReceiveChanges, got {other:?}: {msg:?}"
            ),
        }
        self.send(Value::Array(vec![
            Value::from("DLMessagePing"),
            Value::from("Preparing to get changes for device"),
        ]))
        .await?;
        Ok(())
    }

    /// Send one SDMessageProcessChanges batch. The device answers with
    /// SDMessageRemapRecordIdentifiers mapping our temp ids to real device
    /// ids — or the EMPTY marker for the final empty batch.
    pub async fn send_changes(
        &mut self,
        data_class: &str,
        entities: &[(String, Value)],
        more: bool,
    ) -> anyhow::Result<Value> {
        let mut dict = plist::Dictionary::new();
        for (id, v) in entities {
            dict.insert(id.clone(), v.clone());
        }
        self.send(Value::Array(vec![
            Value::from("SDMessageProcessChanges"),
            Value::from(data_class),
            Value::Dictionary(dict),
            Value::from(more),
            Value::from(EMPTY_PARAMETER_STRING),
        ]))
        .await?;
        let msg = self.recv().await?;
        match arr_str(&msg, 0) {
            Some("SDMessageRemapRecordIdentifiers") => {}
            other => {
                anyhow::bail!("expected SDMessageRemapRecordIdentifiers, got {other:?}: {msg:?}")
            }
        }
        Ok(msg
            .as_array()
            .and_then(|a| a.get(2))
            .cloned()
            .unwrap_or(Value::String(EMPTY_PARAMETER_STRING.into())))
    }

    pub async fn finish(&mut self, data_class: &str) -> anyhow::Result<()> {
        self.send(Value::Array(vec![
            Value::from("SDMessageFinishSessionOnDevice"),
            Value::from(data_class),
        ]))
        .await?;
        let msg = self.recv().await?;
        match arr_str(&msg, 0) {
            Some("SDMessageDeviceFinishedSession") => {}
            other => anyhow::bail!("expected SDMessageDeviceFinishedSession, got {other:?}"),
        }
        self.send(Value::Array(vec![
            Value::from("DLMessageDisconnect"),
            Value::from("All done, thanks for the memories"),
        ]))
        .await?;
        Ok(())
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Boolean(b) => *b,
        Value::Integer(i) => i.as_signed().unwrap_or(0) != 0,
        Value::String(s) => s.eq_ignore_ascii_case("true") || s == "1",
        _ => false,
    }
}

/// Report-only: is Contacts tethered sync permitted on the device? A missing
/// lockdown domain counts as disabled (the device default).
pub async fn tethered_sync_enabled(link: &DeviceLink) -> anyhow::Result<bool> {
    let (mut lockdown, _) = device::lockdown_with_session(link).await?;
    let domain = match lockdown.get_value(None, Some(TETHERED_SYNC_DOMAIN)).await {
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

/// Make sure Contacts tethered sync is permitted. Persists a small lockdown
/// value on the device when it isn't already set (like Xilisoft/iTunes do).
pub async fn ensure_tethered_sync(link: &DeviceLink) -> anyhow::Result<()> {
    if tethered_sync_enabled(link).await? {
        return Ok(());
    }
    eprintln!("mobilesync: enabling Contacts tethered sync (com.apple.mobile.tethered_sync) ...");
    let (mut lockdown, _) = device::lockdown_with_session(link).await?;
    let mut contacts = plist::Dictionary::new();
    contacts.insert("DisableTethered".into(), Value::Boolean(false));
    contacts.insert("SyncingOS".into(), Value::from("Windows"));
    lockdown
        .set_value(
            "Contacts",
            Value::Dictionary(contacts),
            Some(TETHERED_SYNC_DOMAIN),
        )
        .await?;
    eprintln!("mobilesync: tethered sync enabled (persists on the device)");
    Ok(())
}

async fn open_session(
    link: &DeviceLink,
    version: u64,
    device_anchor: Option<&str>,
    computer_anchor: &str,
) -> anyhow::Result<(MobilesyncClient, SessionAccepted)> {
    let mut client = MobilesyncClient::connect(link).await?;
    let (dmaj, dmin) = client.version_exchange().await?;
    eprintln!("mobilesync: device proposed protocol ({dmaj},{dmin})");
    match client
        .start_session(DATA_CLASS_CONTACTS, version, device_anchor, computer_anchor)
        .await?
    {
        StartOutcome::Accepted(a) => Ok((client, a)),
        StartOutcome::Refused(r) => anyhow::bail!("device refused to sync Contacts: {r}"),
        StartOutcome::Cancelled(c) => anyhow::bail!("device cancelled the sync session: {c}"),
    }
}

/// Read every contact from the device. Progress goes to stderr so stdout
/// stays pure JSON.
pub async fn read_contacts(
    link: &DeviceLink,
    state_dir: Option<&Path>,
) -> anyhow::Result<Vec<Contact>> {
    // iOS may advertise Contacts in sync_data_class while leaving the
    // tethered Contacts class disabled. The reference application enables
    // this small lockdown setting before both reads and writes; without it a
    // successful MobileSync session can still return an empty dataset.
    ensure_tethered_sync(link)
        .await
        .context("enable tethered Contacts sync")?;
    let (anchor_state, anchor_path) = load_anchor_state(link, state_dir);
    let (mut client, accepted) = open_session(
        link,
        CONTACTS_DATA_CLASS_VERSION,
        anchor_state.device_anchor.as_deref(),
        &anchor_state.computer_anchor,
    )
    .await
    .context("open the iPhone Contacts sync session")?;
    eprintln!(
        "mobilesync: sync_type={} (device data-class version {})",
        accepted.sync_type, accepted.device_data_class_version
    );
    let (records, _last_id) = client.read_all_records(DATA_CLASS_CONTACTS).await?;
    eprintln!("mobilesync: {} raw records from device", records.len());
    client.end_read_phase(DATA_CLASS_CONTACTS).await?;
    // Even with nothing to change, the trace-verified closing dance applies.
    client.send_changes(DATA_CLASS_CONTACTS, &[], true).await?;
    client.finish(DATA_CLASS_CONTACTS).await?;
    let updated_anchor_state = ContactAnchorState {
        device_anchor: accepted.device_anchor,
        computer_anchor: accepted
            .computer_anchor
            .unwrap_or(anchor_state.computer_anchor),
    };
    persist_anchor_state(anchor_path.as_deref(), &updated_anchor_state, "read");
    Ok(contacts_from_records(&records))
}

/// Push additions, scalar-field updates, and explicitly requested deletions
/// to the device. Deletions are never inferred from a missing local record.
pub async fn apply_contacts(
    link: &DeviceLink,
    edits: &ContactEdits,
    state_dir: Option<&Path>,
) -> anyhow::Result<()> {
    if edits.added.is_empty() && edits.updated.is_empty() && edits.deleted.is_empty() {
        anyhow::bail!("edit file contains no added, updated, or deleted contacts");
    }
    ensure_tethered_sync(link).await?;
    let (anchor_state, anchor_path) = load_anchor_state(link, state_dir);
    let (mut client, accepted) = open_session(
        link,
        CONTACTS_DATA_CLASS_VERSION,
        anchor_state.device_anchor.as_deref(),
        &anchor_state.computer_anchor,
    )
    .await?;
    eprintln!(
        "mobilesync: sync_type={} (device data-class version {})",
        accepted.sync_type, accepted.device_data_class_version
    );
    // The read phase must run first: the device expects the full handshake,
    // and the highest record id tells us where collision-free temp ids start.
    let (records, last_id) = client
        .read_all_records(DATA_CLASS_CONTACTS)
        .await
        .context("read the current iPhone contacts before writing")?;
    let existing: std::collections::HashSet<i64> = contacts_from_records(&records)
        .iter()
        .map(|c| c.id)
        .collect();
    for c in &edits.updated {
        if !existing.contains(&c.id) {
            anyhow::bail!(
                "updated contact '{}' has id {} which does not exist on the device",
                c.display_name(),
                c.id
            );
        }
    }
    for id in &edits.deleted {
        if !existing.contains(id) {
            anyhow::bail!("deleted contact id {id} does not exist on the device");
        }
    }
    eprintln!(
        "mobilesync: {} contacts on device (last id {last_id}); requested changes: {} added, {} updated, {} deleted",
        existing.len(),
        edits.added.len(),
        edits.updated.len(),
        edits.deleted.len()
    );
    client
        .end_read_phase(DATA_CLASS_CONTACTS)
        .await
        .context("finish the iPhone Contacts read phase")?;
    let plan = build_write_plan_for_records(edits, last_id + 100_000, &records)
        .context("build the iPhone Contacts write plan")?;
    let mut assigned = Vec::new();
    for (batch_index, batch) in plan.batches.iter().enumerate() {
        eprintln!(
            "mobilesync: sending Contacts write batch {} ({} entities, more={})",
            batch_index + 1,
            batch.entities.len(),
            batch.more
        );
        let remap = client
            .send_changes(DATA_CLASS_CONTACTS, &batch.entities, batch.more)
            .await
            .with_context(|| format!("send iPhone Contacts write batch {}", batch_index + 1))?;
        if let Some(d) = remap.as_dictionary() {
            for (tmp, real) in d {
                if let Some(s) = real.as_string() {
                    assigned.push((tmp.clone(), s.to_string()));
                }
            }
        }
    }
    client
        .finish(DATA_CLASS_CONTACTS)
        .await
        .context("finish the iPhone Contacts write session")?;
    let updated_anchor_state = ContactAnchorState {
        device_anchor: accepted.device_anchor,
        computer_anchor: accepted
            .computer_anchor
            .unwrap_or(anchor_state.computer_anchor),
    };
    persist_anchor_state(anchor_path.as_deref(), &updated_anchor_state, "write");
    eprintln!(
        "mobilesync: session finished ({} new record ids assigned)",
        assigned.len()
    );
    for (tmp, real) in &assigned {
        eprintln!("mobilesync: device assigned id {real} (temp {tmp})");
    }
    Ok(())
}

/// One-shot diagnostic: tethered-sync report, then session with the given
/// computer data-class version (ladder if None), full record read with raw
/// plist samples, clean finish.
pub async fn probe(link: &DeviceLink, version: Option<u64>, dump: usize) -> anyhow::Result<()> {
    match tethered_sync_enabled(link).await {
        Ok(true) => println!("tethered sync for Contacts: enabled"),
        Ok(false) => println!("tethered sync for Contacts: DISABLED (contacts-apply enables it)"),
        Err(e) => println!("tethered sync for Contacts: unknown ({e})"),
    }
    let ladder: Vec<u64> = match version {
        Some(v) => vec![v],
        None => vec![CONTACTS_DATA_CLASS_VERSION, 3, 4, 2, 1],
    };
    for v in ladder {
        let mut client = MobilesyncClient::connect(link).await?;
        let (dmaj, dmin) = client.version_exchange().await?;
        println!("version exchange ok: device proposed ({dmaj},{dmin}), host claimed 400");
        println!("starting session for {DATA_CLASS_CONTACTS} with computer version {v} ...");
        match client
            .start_session(DATA_CLASS_CONTACTS, v, None, "iPhoneMagic-probe")
            .await?
        {
            StartOutcome::Accepted(a) => {
                println!(
                    "ACCEPTED: sync_type={} device_data_class_version={}",
                    a.sync_type, a.device_data_class_version
                );
                let (records, last_id) = client.read_all_records(DATA_CLASS_CONTACTS).await?;
                println!(
                    "received {} records (last id {last_id}) = {} contacts",
                    records.len(),
                    contacts_from_records(&records).len()
                );
                for (id, rec) in records.iter().take(dump) {
                    let mut xml = Vec::new();
                    plist::to_writer_xml(&mut xml, rec)?;
                    println!("--- record {id} ---\n{}", String::from_utf8_lossy(&xml));
                }
                client.end_read_phase(DATA_CLASS_CONTACTS).await?;
                client.send_changes(DATA_CLASS_CONTACTS, &[], true).await?;
                client.finish(DATA_CLASS_CONTACTS).await?;
                println!("session finished cleanly");
                return Ok(());
            }
            StartOutcome::Refused(r) => println!("REFUSED: {r}"),
            StartOutcome::Cancelled(c) => println!("CANCELLED: {c}"),
        }
    }
    anyhow::bail!("every computer data-class version was refused/cancelled")
}
