use super::*;

fn rec_contact(id: &str) -> (String, Value) {
    (
        id.into(),
        Value::Dictionary(plist::Dictionary::from_iter([
            (
                "RecordEntityName",
                Value::from("com.apple.contacts.Contact"),
            ),
            ("display as company", Value::from("person")),
            ("first name", Value::from("Ada")),
            ("last name", Value::from("Lovelace")),
            ("job title", Value::from("Mathematician")),
        ])),
    )
}

fn rec_phone(id: &str, parent: &str, label: &str, number: &str) -> (String, Value) {
    (
        id.into(),
        Value::Dictionary(plist::Dictionary::from_iter([
            (
                "RecordEntityName",
                Value::from("com.apple.contacts.Phone Number"),
            ),
            ("contact", Value::Array(vec![Value::from(parent)])),
            ("type", Value::from(label)),
            ("value", Value::from(number)),
        ])),
    )
}

fn rec_address(id: &str, parent: &str) -> (String, Value) {
    (
        id.into(),
        Value::Dictionary(plist::Dictionary::from_iter([
            (
                "RecordEntityName",
                Value::from("com.apple.contacts.Street Address"),
            ),
            ("contact", Value::Array(vec![Value::from(parent)])),
            ("type", Value::from("home")),
            ("street", Value::from("1 Analytical Engine Way")),
            ("city", Value::from("London")),
            ("zip", Value::from("SW1A 1AA")),
            ("country", Value::from("UK")),
        ])),
    )
}

#[test]
fn decode_trace_shaped_records() {
    let records = vec![
        rec_contact("8247"),
        rec_phone("3/8247/0", "8247", "_$!<Mobile>!$_", "07700900123"),
        rec_phone("3/8247/1", "8247", "home", "02079460958"),
        rec_address("22/8247/0", "8247"),
    ];
    let contacts = contacts_from_records(&records);
    assert_eq!(contacts.len(), 1);
    let c = &contacts[0];
    assert_eq!(c.id, 8247);
    assert_eq!(c.first, "Ada");
    assert_eq!(c.last, "Lovelace");
    assert_eq!(c.job_title, "Mathematician");
    assert_eq!(c.entries.len(), 3);
    let mobile = c.entries.iter().find(|e| e.label == "Mobile").unwrap();
    assert_eq!(mobile.kind, Kind::Phone);
    assert_eq!(mobile.value, "07700900123");
    assert_eq!(mobile.property, PROP_PHONE);
    let home = c.entries.iter().find(|e| e.label == "Home").unwrap();
    assert_eq!(home.value, "02079460958");
    let addr = c.entries.iter().find(|e| e.kind == Kind::Address).unwrap();
    assert_eq!(
        addr.value,
        "st=1 Analytical Engine Way;city=London;zip=SW1A 1AA;country=UK"
    );
}

#[test]
fn decode_live_shaped_records() {
    // Live iOS (post-iCloud-toggle probe) keys the entity name with the
    // full SyncServices key instead of the legacy plain one.
    let records = vec![
        (
            "172".into(),
            Value::Dictionary(plist::Dictionary::from_iter([
                (
                    "com.apple.syncservices.RecordEntityName",
                    Value::from("com.apple.contacts.Contact"),
                ),
                ("display as company", Value::from("person")),
                ("first name", Value::from("Han")),
                ("last name", Value::from("Bing")),
            ])),
        ),
        (
            "3/172/0".into(),
            Value::Dictionary(plist::Dictionary::from_iter([
                (
                    "com.apple.syncservices.RecordEntityName",
                    Value::from("com.apple.contacts.Phone Number"),
                ),
                ("contact", Value::Array(vec![Value::from("172")])),
                ("type", Value::from("mobile")),
                ("value", Value::from("07700900172")),
            ])),
        ),
    ];
    let contacts = contacts_from_records(&records);
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0].id, 172);
    assert_eq!(contacts[0].first, "Han");
    assert_eq!(contacts[0].entries.len(), 1);
    assert_eq!(contacts[0].entries[0].value, "07700900172");
    assert!(
        contacts[0].extra_fields.is_empty(),
        "the entity key itself must not leak into extra_fields"
    );
}

#[test]
fn write_plan_batches_and_back_refs() {
    let mut added = blank_contact(0);
    added.first = "Grace".into();
    added.last = "Hopper".into();
    added.entries = vec![Entry {
        kind: Kind::Phone,
        property: PROP_PHONE,
        label: "Mobile".into(),
        value: "07700900999".into(),
    }];
    let mut updated = blank_contact(8247);
    updated.first = "Ada".into();
    updated.last = "Byron".into();
    let edits = ContactEdits {
        added: vec![added],
        updated: vec![updated],
        deleted: vec![],
    };
    let plan = build_write_plan(&edits, 900_000).unwrap();
    assert_eq!(plan.batches.len(), 3);
    assert!(plan.batches[0].more);
    assert!(!plan.batches[1].more);
    assert!(plan.batches[2].more && plan.batches[2].entities.is_empty());

    // Updated contacts occupy the batch before added ones (dict order is
    // protocol-irrelevant; the assertion just pins current behavior).
    let (upd_id, _) = &plan.batches[0].entities[0];
    assert_eq!(upd_id, "8247");
    let (added_id, added_rec) = &plan.batches[0].entities[1];
    assert_eq!(added_id, "900000");
    let added_d = added_rec.as_dictionary().unwrap();
    assert_eq!(
        added_d.get("first name").unwrap().as_string(),
        Some("Grace")
    );
    assert_eq!(
        added_d.get(ENTITY_KEY).unwrap().as_string(),
        Some("com.apple.contacts.Contact"),
        "writes must echo the device-form entity key"
    );

    let (child_id, child) = &plan.batches[1].entities[0];
    assert_eq!(child_id, "900001");
    let d = child.as_dictionary().unwrap();
    assert_eq!(
        d.get("contact").unwrap().as_array().unwrap()[0].as_string(),
        Some("900000"),
        "child must reference the parent TEMP id"
    );
    assert_eq!(d.get("type").unwrap().as_string(), Some("mobile"));
    assert_eq!(d.get("value").unwrap().as_string(), Some("07700900999"));
}

#[test]
fn write_contact_omits_vcard_metadata_but_keeps_device_extensions() {
    let mut contact = blank_contact(0);
    contact.first = "John".into();
    contact.extra_fields = vec![
        Field {
            name: "company name".into(),
            value: "Example Co".into(),
        },
        Field {
            name: "VERSION".into(),
            value: "4.0".into(),
        },
        Field {
            name: "FN".into(),
            value: "John Example".into(),
        },
        Field {
            name: "UID".into(),
            value: "vcard-123".into(),
        },
    ];

    let record = contact_plist(&contact, false);
    let fields = record.as_dictionary().unwrap();
    assert_eq!(
        fields.get("company name").and_then(Value::as_string),
        Some("Example Co")
    );
    assert!(!fields.contains_key("VERSION"));
    assert!(!fields.contains_key("FN"));
    assert!(!fields.contains_key("UID"));
}

#[test]
fn updated_contact_rewrites_existing_phone_child_instead_of_skipping_it() {
    let mut updated = blank_contact(8247);
    updated.first = "Ada".into();
    updated.last = "Lovelace".into();
    updated.entries = vec![Entry {
        kind: Kind::Phone,
        property: PROP_PHONE,
        label: "Mobile".into(),
        value: "07700900124".into(),
    }];
    let edits = ContactEdits {
        added: vec![],
        updated: vec![updated],
        deleted: vec![],
    };
    let records = vec![
        rec_contact("8247"),
        rec_phone("3/8247/0", "8247", "mobile", "07700900123"),
    ];

    let plan = build_write_plan_for_records(&edits, 900_000, &records).unwrap();
    let (child_id, child) = &plan.batches[1].entities[0];
    assert_eq!(child_id, "3/8247/0");
    assert_eq!(
        child
            .as_dictionary()
            .unwrap()
            .get("value")
            .unwrap()
            .as_string(),
        Some("07700900124")
    );
}

#[test]
fn updated_contact_writes_the_new_surname_to_the_root_record() {
    let mut updated = blank_contact(229);
    updated.first = "Bruce".into();
    updated.last = "Stubbing".into();
    updated.entries = vec![Entry {
        kind: Kind::Phone,
        property: PROP_PHONE,
        label: "Other".into(),
        value: "+6421743907".into(),
    }];
    let edits = ContactEdits {
        added: vec![],
        updated: vec![updated],
        deleted: vec![],
    };
    let plan = build_write_plan_for_records(
        &edits,
        100_000,
        &[
            rec_contact("229"),
            rec_phone("3/229/0", "229", "other", "+6421743907"),
        ],
    )
    .unwrap();
    let root = plan.batches[0].entities[0].1.as_dictionary().unwrap();
    assert_eq!(
        root.get("first name").and_then(Value::as_string),
        Some("Bruce")
    );
    assert_eq!(
        root.get("last name").and_then(Value::as_string),
        Some("Stubbing")
    );
}

#[test]
fn updated_contact_adds_a_new_email_child_when_local_added_one() {
    let mut updated = blank_contact(8247);
    updated.first = "Ada".into();
    updated.last = "Lovelace".into();
    updated.entries = vec![Entry {
        kind: Kind::Email,
        property: PROP_EMAIL,
        label: "Work".into(),
        value: "ada@example.test".into(),
    }];
    let edits = ContactEdits {
        added: vec![],
        updated: vec![updated],
        deleted: vec![],
    };
    let records = vec![rec_contact("8247")];

    let plan = build_write_plan_for_records(&edits, 900_000, &records).unwrap();
    let (child_id, child) = &plan.batches[1].entities[0];
    assert_eq!(child_id, "900000");
    assert_eq!(
        child
            .as_dictionary()
            .unwrap()
            .get("contact")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .as_string(),
        Some("8247")
    );
    assert_eq!(
        child
            .as_dictionary()
            .unwrap()
            .get("value")
            .unwrap()
            .as_string(),
        Some("ada@example.test")
    );
}

#[test]
fn delete_plan_removes_children_before_contact_root() {
    let edits = ContactEdits {
        added: vec![],
        updated: vec![],
        deleted: vec![8247],
    };
    let records = vec![
        rec_contact("8247"),
        rec_phone("3/8247/0", "8247", "mobile", "07700900123"),
        rec_address("22/8247/0", "8247"),
    ];

    let plan = build_write_plan_for_records(&edits, 900_000, &records).unwrap();
    assert_eq!(plan.batches.len(), 2);
    assert!(plan.batches[0].more);
    assert_eq!(
        plan.batches[0]
            .entities
            .iter()
            .map(|(id, value)| (id.as_str(), value.as_string()))
            .collect::<Vec<_>>(),
        vec![
            ("22/8247/0", Some("22/8247/0")),
            ("3/8247/0", Some("3/8247/0")),
            ("8247", Some("8247")),
        ]
    );
    assert!(plan.batches[1].entities.is_empty());
}

#[test]
fn delete_plan_rejects_an_unknown_contact_id() {
    let edits = ContactEdits {
        added: vec![],
        updated: vec![],
        deleted: vec![9999],
    };
    let error = match build_write_plan_for_records(&edits, 900_000, &[rec_contact("8247")]) {
        Ok(_) => panic!("unknown phone contact must not produce a delete plan"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("does not exist on the device"));
}

#[test]
fn address_round_trip_is_stable() {
    let d = plist::Dictionary::from_iter([
        ("street", Value::from("1 Analytical Engine Way")),
        ("street 2", Value::from("Room 2")),
        ("city", Value::from("London")),
        ("zip", Value::from("SW1A 1AA")),
        ("country", Value::from("UK")),
    ]);
    let joined = join_address(&d);
    let slots = split_address(&joined);
    assert_eq!(slots[0], "1 Analytical Engine Way");
    assert_eq!(slots[1], "Room 2");
    assert_eq!(slots[2], "London");
    assert_eq!(slots[4], "SW1A 1AA");
    assert_eq!(slots[5], "UK");
    // And a sparse record (no street 2 / state) stays stable too.
    let sparse = plist::Dictionary::from_iter([
        ("street", Value::from("9 Main St")),
        ("city", Value::from("Bristol")),
    ]);
    let sparse_slots = split_address(&join_address(&sparse));
    assert_eq!(sparse_slots[0], "9 Main St");
    assert_eq!(sparse_slots[2], "Bristol");
    assert_eq!(sparse_slots[1], "");
}
