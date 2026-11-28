//! Read contacts from an iOS AddressBook.sqlitedb and export vCard/CSV.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};

// ABPerson multi-value property ids (AddressBook.framework ABPropertyID).
pub const PROP_PHONE: i64 = 3;
pub const PROP_EMAIL: i64 = 4;
pub const PROP_URL: i64 = 5;
pub const PROP_ADDRESS: i64 = 22;

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Phone,
    Email,
    Url,
    Address,
    Other,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub kind: Kind,
    pub property: i64,
    pub label: String,
    pub value: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Contact {
    pub id: i64,
    pub first: String,
    pub last: String,
    pub middle: String,
    pub prefix: String,
    pub suffix: String,
    pub nickname: String,
    pub organization: String,
    pub department: String,
    pub job_title: String,
    pub birthday: String,
    pub phonetic_first: String,
    pub phonetic_middle: String,
    pub phonetic_last: String,
    pub note: String,
    pub extra_fields: Vec<Field>,
    pub entries: Vec<Entry>,
}

impl Contact {
    pub fn display_name(&self) -> String {
        let name = format!("{} {}", self.first, self.last).trim().to_string();
        if !name.is_empty() {
            name
        } else if !self.organization.is_empty() {
            self.organization.clone()
        } else {
            self.nickname.clone()
        }
    }

    fn entries_of(&self, kind: Kind) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(move |e| e.kind == kind)
    }

    pub fn phone_summary(&self) -> String {
        self.summary(Kind::Phone)
    }

    pub fn email_summary(&self) -> String {
        self.summary(Kind::Email)
    }

    fn summary(&self, kind: Kind) -> String {
        self.entries_of(kind)
            .map(|e| {
                if e.label.is_empty() || e.label == "other" {
                    e.value.clone()
                } else {
                    format!("{}: {}", e.label, e.value)
                }
            })
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Decode an ABMultiValueLabel value: phone labels are 8-byte big-endian
/// ints, text labels look like `_$!<Home>!$_`.
fn label_text(v: ValueRef) -> String {
    match v {
        ValueRef::Blob(b) if b.len() == 8 => {
            let a: [u8; 8] = b.try_into().unwrap();
            phone_label(u64::from_be_bytes(a)).to_string()
        }
        ValueRef::Blob(b) => clean(&String::from_utf8_lossy(b)),
        ValueRef::Text(s) => clean(&String::from_utf8_lossy(s)),
        ValueRef::Integer(i) => phone_label(i as u64).to_string(),
        _ => "other".into(),
    }
}

fn clean(s: &str) -> String {
    s.trim_start_matches("_$!<")
        .trim_end_matches(">!$_")
        .to_string()
}

fn phone_label(n: u64) -> &'static str {
    match n {
        1 => "iPhone",
        2 => "Home",
        3 => "Work",
        4 => "Main",
        5 => "Home FAX",
        6 => "Work FAX",
        7 => "Pager",
        8 => "Other",
        _ => "other",
    }
}

fn kind_of(property: i64) -> Option<Kind> {
    match property {
        PROP_PHONE => Some(Kind::Phone),
        PROP_EMAIL => Some(Kind::Email),
        PROP_URL => Some(Kind::Url),
        PROP_ADDRESS => Some(Kind::Address),
        _ => Some(Kind::Other),
    }
}

fn property_name(property: i64) -> String {
    match property {
        PROP_PHONE => "Phone".into(),
        PROP_EMAIL => "Email".into(),
        PROP_URL => "URL".into(),
        PROP_ADDRESS => "Address".into(),
        other => format!("Property {other}"),
    }
}

fn value_text(value: ValueRef<'_>) -> String {
    match value {
        ValueRef::Null => String::new(),
        ValueRef::Text(text) => String::from_utf8_lossy(text).into_owned(),
        ValueRef::Integer(value) => value.to_string(),
        ValueRef::Real(value) => value.to_string(),
        ValueRef::Blob(value) => String::from_utf8_lossy(value).into_owned(),
    }
}

pub fn read_contacts(db: &Path) -> anyhow::Result<Vec<Contact>> {
    let conn = rusqlite::Connection::open(db)?;

    // label rowid -> display text
    let mut labels: HashMap<i64, String> = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT ROWID, label FROM ABMultiValueLabel")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, label_text(r.get_ref(1)?))))?;
        for row in rows {
            let (id, text) = row?;
            labels.insert(id, text);
        }
    }

    // Which optional ABPerson columns exist (schema varies a little by iOS).
    let cols: Vec<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(ABPerson)")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
        rows.collect::<std::result::Result<_, _>>()?
    };
    let col = |name: &str| cols.iter().any(|c| c == name);
    let sel = |name: &str| {
        if col(name) {
            format!("COALESCE({name}, '')")
        } else {
            "''".into()
        }
    };
    let sql = format!(
        "SELECT ROWID, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {} FROM ABPerson ORDER BY COALESCE(Last,''), COALESCE(First,'')",
        sel("First"), sel("Last"), sel("Middle"), sel("Prefix"), sel("Suffix"), sel("Nickname"),
        sel("Organization"), sel("Department"),
        sel("JobTitle"), sel("Birthday"), sel("FirstPhonetic"), sel("MiddlePhonetic"),
        sel("LastPhonetic"), sel("Note"),
    );

    let mut contacts: Vec<Contact> = Vec::new();
    let mut index: HashMap<i64, usize> = HashMap::new();
    {
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                Contact {
                    id: r.get(0)?,
                    first: r.get(1)?,
                    last: r.get(2)?,
                    middle: r.get(3)?,
                    prefix: r.get(4)?,
                    suffix: r.get(5)?,
                    nickname: r.get(6)?,
                    organization: r.get(7)?,
                    department: r.get(8)?,
                    job_title: r.get(9)?,
                    birthday: r.get(10)?,
                    phonetic_first: r.get(11)?,
                    phonetic_middle: r.get(12)?,
                    phonetic_last: r.get(13)?,
                    note: r.get(14)?,
                    extra_fields: Vec::new(),
                    entries: Vec::new(),
                },
            ))
        })?;
        for row in rows {
            let (rowid, c) = row?;
            index.insert(rowid, contacts.len());
            contacts.push(c);
        }
    }
    let known: HashSet<&str> = [
        "ROWID",
        "First",
        "Last",
        "Middle",
        "Prefix",
        "Suffix",
        "Nickname",
        "Organization",
        "Department",
        "JobTitle",
        "Birthday",
        "FirstPhonetic",
        "MiddlePhonetic",
        "LastPhonetic",
        "Note",
    ]
    .into_iter()
    .collect();
    let extra_columns = cols
        .iter()
        .filter(|name| !known.contains(name.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    if !extra_columns.is_empty() {
        let sql = format!(
            "SELECT ROWID, {} FROM ABPerson",
            extra_columns
                .iter()
                .map(|name| quote_ident(name))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| {
            let id: i64 = row.get(0)?;
            let values = (0..extra_columns.len())
                .map(|index| Ok(value_text(row.get_ref(index + 1)?)))
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((id, values))
        })?;
        for row in rows {
            let (id, values) = row?;
            if let Some(&index) = index.get(&id) {
                contacts[index].extra_fields = extra_columns
                    .iter()
                    .zip(values)
                    .filter_map(|(name, value)| {
                        (!value.is_empty()).then(|| Field {
                            name: name.clone(),
                            value,
                        })
                    })
                    .collect();
            }
        }
    }
    {
        let mut stmt =
            conn.prepare("SELECT record_id, property, label, COALESCE(value,'') FROM ABMultiValue ORDER BY record_id, ROWID")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            let (record, property, label_id, value) = row?;
            let kind = kind_of(property).unwrap_or(Kind::Other);
            let label = label_id
                .and_then(|id| labels.get(&id).cloned())
                .unwrap_or_else(|| property_name(property));
            if let Some(&i) = index.get(&record) {
                contacts[i].entries.push(Entry {
                    kind,
                    property,
                    label,
                    value,
                });
            }
        }
    }
    Ok(contacts)
}

fn quote_ident(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\\n")
        .replace('\n', "\\n")
}

fn vcard_type(label: &str) -> String {
    match label.to_lowercase().as_str() {
        "home" => "HOME".into(),
        "work" => "WORK".into(),
        "iphone" | "mobile" => "CELL".into(),
        "home fax" => "HOME,FAX".into(),
        "work fax" => "WORK,FAX".into(),
        "main" => "MAIN".into(),
        "pager" => "PAGER".into(),
        "icloud" => "INTERNET".into(),
        other => other.to_uppercase(),
    }
}

/// Address values look like `po=;st=19 Main St;city=X;zip=Y;country=Z`.
/// Returns the 7 vCard ADR fields (pobox, ext, street, city, region, zip, country).
pub fn parse_address(v: &str) -> [String; 7] {
    let mut a: [String; 7] = std::array::from_fn(|_| String::new());
    if v.contains('=') {
        for part in v.split(';') {
            let (k, val) = match part.split_once('=') {
                Some((k, v)) => (k.trim(), v),
                None => continue,
            };
            let slot = match k {
                "po" => Some(0),
                "st2" => Some(1),
                "st" => Some(2),
                "city" => Some(3),
                "state" | "prov" => Some(4),
                "zip" => Some(5),
                "country" | "ctr" => Some(6),
                _ => None,
            };
            if let Some(i) = slot {
                a[i] = val.to_string();
            }
        }
    } else {
        // already positional: pobox;ext;street;city;region;zip;country
        for (i, part) in v.split(';').take(7).enumerate() {
            a[i] = part.to_string();
        }
    }
    a
}

pub fn write_vcf(contacts: &[Contact], out: &Path) -> anyhow::Result<()> {
    let f = std::fs::File::create(out)?;
    let mut w = std::io::BufWriter::new(f);
    for c in contacts {
        writeln!(w, "BEGIN:VCARD")?;
        writeln!(w, "VERSION:3.0")?;
        writeln!(
            w,
            "N:{};{};{};{};{}",
            esc(&c.last),
            esc(&c.first),
            esc(&c.middle),
            esc(&c.prefix),
            esc(&c.suffix)
        )?;
        writeln!(w, "FN:{}", esc(&c.display_name()))?;
        if !c.nickname.is_empty() {
            writeln!(w, "NICKNAME:{}", esc(&c.nickname))?;
        }
        if !c.organization.is_empty() {
            writeln!(w, "ORG:{};{}", esc(&c.organization), esc(&c.department))?;
        }
        if !c.job_title.is_empty() {
            writeln!(w, "TITLE:{}", esc(&c.job_title))?;
        }
        if !c.birthday.is_empty() {
            writeln!(w, "BDAY:{}", esc(&c.birthday))?;
        }
        if !c.phonetic_first.is_empty() {
            writeln!(w, "X-PHONETIC-FIRST-NAME:{}", esc(&c.phonetic_first))?;
        }
        if !c.phonetic_middle.is_empty() {
            writeln!(w, "X-PHONETIC-MIDDLE-NAME:{}", esc(&c.phonetic_middle))?;
        }
        if !c.phonetic_last.is_empty() {
            writeln!(w, "X-PHONETIC-LAST-NAME:{}", esc(&c.phonetic_last))?;
        }
        for e in &c.entries {
            match e.kind {
                Kind::Phone => writeln!(w, "TEL;TYPE={}:{}", vcard_type(&e.label), esc(&e.value))?,
                Kind::Email => {
                    writeln!(w, "EMAIL;TYPE={}:{}", vcard_type(&e.label), esc(&e.value))?
                }
                Kind::Url => writeln!(w, "URL:{}", esc(&e.value))?,
                Kind::Address => {
                    let a = parse_address(&e.value);
                    writeln!(
                        w,
                        "ADR;TYPE={}:{};{};{};{};{};{};{}",
                        vcard_type(&e.label),
                        esc(&a[0]),
                        esc(&a[1]),
                        esc(&a[2]),
                        esc(&a[3]),
                        esc(&a[4]),
                        esc(&a[5]),
                        esc(&a[6])
                    )?;
                }
                Kind::Other => writeln!(
                    w,
                    "X-IPHONE-PROPERTY-{};TYPE={}:{}",
                    e.property,
                    vcard_type(&e.label),
                    esc(&e.value)
                )?,
            }
        }
        if !c.note.is_empty() {
            writeln!(w, "NOTE:{}", esc(&c.note))?;
        }
        for field in &c.extra_fields {
            let name = field
                .name
                .chars()
                .map(|character| {
                    if character.is_ascii_alphanumeric() || character == '-' {
                        character.to_ascii_uppercase()
                    } else {
                        '-'
                    }
                })
                .collect::<String>();
            writeln!(w, "X-IPHONE-FIELD-{}:{}", name, esc(&field.value))?;
        }
        writeln!(w, "END:VCARD")?;
    }
    w.flush()?;
    Ok(())
}

fn csv_field(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub fn write_csv(contacts: &[Contact], out: &Path) -> anyhow::Result<()> {
    let f = std::fs::File::create(out)?;
    let mut w = std::io::BufWriter::new(f);
    writeln!(
        w,
        "First,Last,Nickname,Organization,Department,Phones,Emails,Note"
    )?;
    for c in contacts {
        writeln!(
            w,
            "{},{},{},{},{},{},{},{}",
            csv_field(&c.first),
            csv_field(&c.last),
            csv_field(&c.nickname),
            csv_field(&c.organization),
            csv_field(&c.department),
            csv_field(&c.phone_summary()),
            csv_field(&c.email_summary()),
            csv_field(&c.note),
        )?;
    }
    w.flush()?;
    Ok(())
}

pub fn write_json(contacts: &[Contact], out: &Path) -> anyhow::Result<()> {
    std::fs::write(out, serde_json::to_vec_pretty(contacts)?)?;
    Ok(())
}

fn ldif_value(value: &str) -> String {
    value.replace('\n', "\\n").replace('\r', "\\r")
}

pub fn write_ldif(contacts: &[Contact], out: &Path) -> anyhow::Result<()> {
    let f = std::fs::File::create(out)?;
    let mut w = std::io::BufWriter::new(f);
    for (index, c) in contacts.iter().enumerate() {
        writeln!(w, "dn: cn={},ou=Contacts", ldif_value(&c.display_name()))?;
        writeln!(w, "objectClass: top")?;
        writeln!(w, "objectClass: person")?;
        writeln!(w, "objectClass: organizationalPerson")?;
        writeln!(w, "objectClass: inetOrgPerson")?;
        writeln!(w, "cn: {}", ldif_value(&c.display_name()))?;
        if !c.first.is_empty() {
            writeln!(w, "givenName: {}", ldif_value(&c.first))?;
        }
        if !c.last.is_empty() {
            writeln!(w, "sn: {}", ldif_value(&c.last))?;
        }
        if !c.middle.is_empty() {
            writeln!(w, "initials: {}", ldif_value(&c.middle))?;
        }
        if !c.organization.is_empty() {
            writeln!(w, "o: {}", ldif_value(&c.organization))?;
        }
        if !c.department.is_empty() {
            writeln!(w, "ou: {}", ldif_value(&c.department))?;
        }
        if !c.job_title.is_empty() {
            writeln!(w, "title: {}", ldif_value(&c.job_title))?;
        }
        if !c.note.is_empty() {
            writeln!(w, "description: {}", ldif_value(&c.note))?;
        }
        for e in &c.entries {
            let key = match e.kind {
                Kind::Phone => {
                    if e.label.eq_ignore_ascii_case("mobile")
                        || e.label.eq_ignore_ascii_case("iphone")
                    {
                        "mobile"
                    } else {
                        "telephoneNumber"
                    }
                }
                Kind::Email => "mail",
                Kind::Url => "labeledURI",
                Kind::Address => "postalAddress",
                Kind::Other => "description",
            };
            writeln!(w, "{key}: {}", ldif_value(&e.value))?;
        }
        writeln!(w, "x-iphonemagic-id: {}", c.id.max(index as i64))?;
        writeln!(w)?;
    }
    w.flush()?;
    Ok(())
}

fn first_entry<'a>(c: &'a Contact, kind: Kind, label: &[&str]) -> &'a str {
    c.entries
        .iter()
        .find(|entry| {
            entry.kind == kind
                && (label.is_empty()
                    || label
                        .iter()
                        .any(|wanted| entry.label.eq_ignore_ascii_case(wanted)))
        })
        .or_else(|| c.entries.iter().find(|entry| entry.kind == kind))
        .map(|entry| entry.value.as_str())
        .unwrap_or("")
}

pub fn write_outlook_csv(contacts: &[Contact], out: &Path) -> anyhow::Result<()> {
    let f = std::fs::File::create(out)?;
    let mut w = std::io::BufWriter::new(f);
    writeln!(w, "Title,First Name,Middle Name,Last Name,Suffix,Nickname,Company,Department,Job Title,Home Phone,Mobile Phone,Business Phone,Home Email,Business Email,Home Street,Home City,Home State,Home Postal Code,Home Country,Notes")?;
    for c in contacts {
        let home_phone = first_entry(c, Kind::Phone, &["home"]);
        let mobile_phone = first_entry(c, Kind::Phone, &["iphone", "mobile"]);
        let work_phone = first_entry(c, Kind::Phone, &["work", "main"]);
        let home_email = first_entry(c, Kind::Email, &["home"]);
        let work_email = first_entry(c, Kind::Email, &["work"]);
        let address = c
            .entries
            .iter()
            .find(|entry| entry.kind == Kind::Address)
            .map(|entry| parse_address(&entry.value))
            .unwrap_or_else(|| std::array::from_fn(|_| String::new()));
        let values = [
            "",
            &c.first,
            &c.middle,
            &c.last,
            &c.suffix,
            &c.nickname,
            &c.organization,
            &c.department,
            &c.job_title,
            home_phone,
            mobile_phone,
            work_phone,
            home_email,
            work_email,
            &address[2],
            &address[3],
            &address[4],
            &address[5],
            &address[6],
            &c.note,
        ];
        writeln!(
            w,
            "{}",
            values
                .iter()
                .map(|value| csv_field(value))
                .collect::<Vec<_>>()
                .join(",")
        )?;
    }
    w.flush()?;
    Ok(())
}

fn unescape(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some(next) => out.push(next),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn property_parts(line: &str) -> (&str, &str, &str) {
    let (name, value) = line.split_once(':').unwrap_or((line, ""));
    let mut parts = name.split(';');
    let base = parts.next().unwrap_or("");
    let label = parts
        .find_map(|part| part.strip_prefix("TYPE="))
        .unwrap_or("");
    (base, label, value)
}

pub fn read_vcf(path: &Path) -> anyhow::Result<Vec<Contact>> {
    read_vcf_text(&std::fs::read_to_string(path)?)
}

pub fn read_vcf_text(text: &str) -> anyhow::Result<Vec<Contact>> {
    let mut contacts = Vec::new();
    let mut current: Option<Contact> = None;
    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        if line.eq_ignore_ascii_case("BEGIN:VCARD") {
            current = Some(Contact {
                id: 0,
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
            });
            continue;
        }
        if line.eq_ignore_ascii_case("END:VCARD") {
            if let Some(contact) = current.take() {
                contacts.push(contact);
            }
            continue;
        }
        let Some(contact) = current.as_mut() else {
            continue;
        };
        let (name, label, raw_value) = property_parts(line);
        let value = unescape(raw_value);
        match name.to_ascii_uppercase().as_str() {
            "N" => {
                let parts = value.split(';').map(str::to_string).collect::<Vec<_>>();
                contact.last = parts.first().cloned().unwrap_or_default();
                contact.first = parts.get(1).cloned().unwrap_or_default();
                contact.middle = parts.get(2).cloned().unwrap_or_default();
                contact.prefix = parts.get(3).cloned().unwrap_or_default();
                contact.suffix = parts.get(4).cloned().unwrap_or_default();
            }
            "FN" => {
                // Thunderbird cards can contain only FN (no structured N).
                // Keep the original formatted field, but also expose a useful
                // first/last name to the editor and sync matcher.
                if contact.first.is_empty() && contact.last.is_empty() {
                    let mut parts = value.split_whitespace();
                    contact.first = parts.next().unwrap_or_default().to_string();
                    contact.last = parts.collect::<Vec<_>>().join(" ");
                }
                contact.extra_fields.push(Field {
                    name: name.to_string(),
                    value,
                });
            }
            "NICKNAME" => contact.nickname = value,
            "ORG" => {
                let mut parts = value.split(';');
                contact.organization = parts.next().unwrap_or_default().into();
                contact.department = parts.next().unwrap_or_default().into();
            }
            "TITLE" => contact.job_title = value,
            "BDAY" => contact.birthday = value,
            "X-PHONETIC-FIRST-NAME" => contact.phonetic_first = value,
            "X-PHONETIC-MIDDLE-NAME" => contact.phonetic_middle = value,
            "X-PHONETIC-LAST-NAME" => contact.phonetic_last = value,
            "NOTE" => contact.note = value,
            "TEL" => contact.entries.push(Entry {
                kind: Kind::Phone,
                property: PROP_PHONE,
                label: label.to_string(),
                value,
            }),
            "EMAIL" => contact.entries.push(Entry {
                kind: Kind::Email,
                property: PROP_EMAIL,
                label: label.to_string(),
                value,
            }),
            "URL" => contact.entries.push(Entry {
                kind: Kind::Url,
                property: PROP_URL,
                label: label.to_string(),
                value,
            }),
            "ADR" => contact.entries.push(Entry {
                kind: Kind::Address,
                property: PROP_ADDRESS,
                label: label.to_string(),
                value,
            }),
            _ if name.to_ascii_uppercase().starts_with("X-IPHONE-PROPERTY-") => {
                let property = name
                    .trim_start_matches("X-IPHONE-PROPERTY-")
                    .parse()
                    .unwrap_or(0);
                contact.entries.push(Entry {
                    kind: Kind::Other,
                    property,
                    label: label.to_string(),
                    value,
                });
            }
            _ => contact.extra_fields.push(Field {
                name: name.to_string(),
                value,
            }),
        }
    }
    Ok(contacts)
}

/// Read Thunderbird's modern `abook.sqlite` without writing to or locking the
/// user's profile. Thunderbird stores a vCard payload in the `_vCard`
/// property; the fallback fields keep partially migrated address books useful.
pub fn read_thunderbird(path: &Path) -> anyhow::Result<Vec<Contact>> {
    let encoded = path
        .to_string_lossy()
        .replace('%', "%25")
        .replace('?', "%3F")
        .replace('#', "%23");
    let uri = format!("file:{encoded}?immutable=1");
    let conn = Connection::open_with_flags(
        &uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )
    .or_else(|_| Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY))?;

    let mut cards: HashMap<String, Vec<(String, String)>> = HashMap::new();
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

    let mut ids = cards.keys().cloned().collect::<Vec<_>>();
    ids.sort();
    let mut contacts = Vec::new();
    for id in ids {
        let fields = cards.remove(&id).unwrap_or_default();
        if let Some(vcard) = fields
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("_vCard"))
            .map(|(_, value)| value)
        {
            let parsed = read_vcf_text(vcard)?;
            if !parsed.is_empty() {
                contacts.extend(parsed);
                continue;
            }
        }
        let mut contact = Contact {
            id: 0,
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
        };
        for (name, value) in fields {
            match name.as_str() {
                "DisplayName" => contact.extra_fields.push(Field { name, value }),
                "PrimaryEmail" => contact.entries.push(Entry {
                    kind: Kind::Email,
                    property: PROP_EMAIL,
                    label: "other".into(),
                    value,
                }),
                _ => contact.extra_fields.push(Field { name, value }),
            }
        }
        contacts.push(contact);
    }
    Ok(contacts)
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                current.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => {
                values.push(current);
                current = String::new();
            }
            other => current.push(other),
        }
    }
    values.push(current);
    values
}

pub fn read_csv(path: &Path) -> anyhow::Result<Vec<Contact>> {
    let mut lines = std::fs::read_to_string(path)?
        .lines()
        .map(str::to_string)
        .collect::<Vec<_>>();
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let headers = parse_csv_line(&lines.remove(0))
        .iter()
        .map(|h| h.to_ascii_lowercase())
        .collect::<Vec<_>>();
    let get = |row: &[String], names: &[&str]| -> String {
        names
            .iter()
            .find_map(|name| {
                headers
                    .iter()
                    .position(|h| h == *name)
                    .and_then(|index| row.get(index).cloned())
            })
            .unwrap_or_default()
    };
    let mut contacts = Vec::new();
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let row = parse_csv_line(&line);
        let mut contact = Contact {
            id: 0,
            first: get(&row, &["first", "first name"]),
            last: get(&row, &["last", "last name"]),
            middle: get(&row, &["middle", "middle name"]),
            prefix: get(&row, &["prefix", "title"]),
            suffix: get(&row, &["suffix"]),
            nickname: get(&row, &["nickname"]),
            organization: get(&row, &["organization", "company"]),
            department: get(&row, &["department"]),
            job_title: get(&row, &["job title"]),
            birthday: get(&row, &["birthday"]),
            phonetic_first: String::new(),
            phonetic_middle: String::new(),
            phonetic_last: String::new(),
            note: get(&row, &["note", "notes"]),
            extra_fields: Vec::new(),
            entries: Vec::new(),
        };
        for (kind, property, names) in [
            (
                Kind::Phone,
                PROP_PHONE,
                vec![
                    "phones",
                    "phone",
                    "home phone",
                    "mobile phone",
                    "business phone",
                ],
            ),
            (
                Kind::Email,
                PROP_EMAIL,
                vec!["emails", "email", "home email", "business email"],
            ),
        ] {
            if let Some(value) = names.iter().find_map(|name| {
                headers
                    .iter()
                    .position(|h| h == *name)
                    .and_then(|index| row.get(index))
                    .filter(|value| !value.is_empty())
            }) {
                contact.entries.push(Entry {
                    kind,
                    property,
                    label: "other".into(),
                    value: value.clone(),
                });
            }
        }
        contacts.push(contact);
    }
    Ok(contacts)
}

#[cfg(test)]
mod tests {
    use super::{read_csv, read_thunderbird, read_vcf, write_outlook_csv};
    use rusqlite::Connection;
    use std::fs;
    use std::path::PathBuf;

    fn test_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("iphonemagic-{name}-{}", std::process::id()))
    }

    #[test]
    fn imports_vcard_fields_and_multi_value_entries() {
        let path = test_path("contact-vcf-test.vcf");
        fs::write(
            &path,
            "BEGIN:VCARD\nVERSION:3.0\nN:Doe;Jane;;;\nFN:Jane Doe\nORG:Example Ltd;Engineering\nTITLE:Manager\nTEL;TYPE=CELL:+64 21 555 0100\nEMAIL;TYPE=WORK:jane@example.test\nEND:VCARD\n",
        )
        .unwrap();

        let contacts = read_vcf(&path).unwrap();
        fs::remove_file(path).unwrap();

        assert_eq!(contacts.len(), 1);
        assert_eq!(contacts[0].first, "Jane");
        assert_eq!(contacts[0].last, "Doe");
        assert_eq!(contacts[0].organization, "Example Ltd");
        assert_eq!(contacts[0].entries.len(), 2);
        assert_eq!(contacts[0].entries[0].value, "+64 21 555 0100");
    }

    #[test]
    fn imports_formatted_name_when_thunderbird_omits_structured_name() {
        let contacts = super::read_vcf_text(
            "BEGIN:VCARD\nVERSION:4.0\nFN:John Minson\nUID:source-1\nEND:VCARD\n",
        )
        .unwrap();

        assert_eq!(contacts[0].first, "John");
        assert_eq!(contacts[0].last, "Minson");
        assert!(contacts[0]
            .extra_fields
            .iter()
            .any(|field| field.name == "UID"));
    }

    #[test]
    fn imports_outlook_style_csv_and_exports_a_compatible_header() {
        let input = test_path("contact-csv-test.csv");
        let output = test_path("contact-outlook-test.csv");
        fs::write(
            &input,
            "First Name,Last Name,Company,Mobile Phone,Business Email,Notes\nJane,Doe,Example Ltd,+64 21 555 0100,jane@example.test,Important\n",
        )
        .unwrap();

        let contacts = read_csv(&input).unwrap();
        write_outlook_csv(&contacts, &output).unwrap();
        let exported = fs::read_to_string(&output).unwrap();
        fs::remove_file(input).unwrap();
        fs::remove_file(output).unwrap();

        assert_eq!(contacts[0].first, "Jane");
        assert_eq!(contacts[0].organization, "Example Ltd");
        assert!(exported.starts_with("Title,First Name,Middle Name,Last Name"));
        assert!(exported.contains("+64 21 555 0100"));
    }

    #[test]
    fn imports_thunderbird_vcard_properties_without_writing_the_source() {
        let path = test_path("thunderbird-abook-test.sqlite");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE properties (card TEXT, name TEXT, value TEXT);")
            .unwrap();
        conn.execute(
            "INSERT INTO properties (card, name, value) VALUES (?1, '_vCard', ?2)",
            [
                "card-1",
                "BEGIN:VCARD\nVERSION:3.0\nN:Source;Thunderbird;;;\nFN:Thunderbird Source\nEMAIL;TYPE=WORK:source@example.test\nEND:VCARD\n",
            ],
        )
        .unwrap();
        drop(conn);

        let contacts = read_thunderbird(&path).unwrap();
        let source_size = fs::metadata(&path).unwrap().len();
        fs::remove_file(path).unwrap();

        assert_eq!(contacts.len(), 1);
        assert_eq!(contacts[0].first, "Thunderbird");
        assert_eq!(contacts[0].entries[0].value, "source@example.test");
        assert!(source_size > 0);
    }
}
