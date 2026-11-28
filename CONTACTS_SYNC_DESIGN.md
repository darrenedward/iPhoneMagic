# Contact sync design

iPhoneMagic has two different contact mechanisms. They must remain separate in
the UI and in the code.

## 1. Full backup is not normal contact sync

`MobileBackup2` creates a device backup and exposes the address-book database
inside that backup. It is useful for an explicit safety copy, recovery, and
offline export, but it is expensive, needs free disk space, and can ask iOS for
the device passcode. It must not be used when the user opens the Phone tab or
requests a normal contact sync.

The existing `contacts` CLI command remains the explicit backup/export path.

## 2. Normal contact sync uses MobileSync

The live path uses the device-link MobileSync service:

1. Start `com.apple.mobilesync` through lockdown and establish the pairing-backed
   TLS session.
2. Start the `com.apple.Contacts` data class with persisted device and
   timestamp-style computer anchors, plus data-class version `106`.
3. Pull all records on first sync, or changed records on later fast syncs.
   A contact is a root record; phone numbers, email addresses, URLs, and
   addresses are child records referring to the root id.
4. Acknowledge each received batch and finish the session cleanly.
5. Normalize the records into the shared `Contact` model and compare them with
   the selected desktop address-book source/local workspace.
6. Show a review plan: phone-only, local-only, changed on one side, changed on
   both sides, same-source duplicate groups, probable name matches, and
   deletions. Duplicate groups are classified using UID, email, normalized
   phone, organization, and fuzzy name evidence; same-name-only matches are
   never merged automatically.
7. For the safe merge path, the GUI's `Sync both ways` action pulls phone-only
   contacts into Local and sends Local additions/updates back to the iPhone.
   The directional actions remain available for users who want to review one
   side at a time.
8. The Phone view owns the explicit full refresh. Write actions use that loaded
   snapshot, and the native write session rereads the device before applying
   changes, avoiding a second blocking read in the GUI.
9. Only after explicit confirmation, send approved entities in batches, accept
   identifier remaps, finish the session, and then persist the returned
   per-device Contacts anchor.

The current CLI has the read path as `contacts-list` and a reviewed write path
as `contacts-apply`. The GUI Phone view now uses `contacts-list`; it no longer
creates a backup just to display contacts. The write path supports additions
and field updates, plus explicitly confirmed phone-side deletion. Deletion is
available from the Phone view and duplicate review, but remains separate from
normal two-way merge: a missing Local record never implicitly deletes a phone
record.

## Evidence from the reference application

The decompiled reference application used during development contains both
paths. Its `ContactDeviceAction`, `ModifyContactsAction`, and
`RestoreContactsAction` use the device-side Contacts sync protocol, including
`SDMessageSyncDataClassWithComputer`, `SDMessageSyncDataClassWithDevice`, and
`Contacts-Device-Anchor`. Its separate backup path contains
`com.apple.mobilebackup2` and backup/restore actions. This confirms that the
backup is not the normal sync transport.

## Safety rules

- Never run a full backup implicitly from Phone, Local, or Sync.
- Never write to the iPhone while merely refreshing or comparing.
- Keep the selected Thunderbird/Mailcraft source read-only; copy into the
  iPhoneMagic workspace before planning changes.
- Persist anchors only after a complete successful session.
- Treat deletion as an explicit, separately confirmed operation.
- Warn when iCloud Contacts may prevent tethered device sync; do not silently
  disable or alter the account.
- If the device reports an iCloud-only Contacts source and MobileSync returns
  zero entities, explain that state instead of presenting it as an empty phone.

## 4. iCloud Contacts are a separate source

The device can report `iCloud` as the active Contacts account while the live
USB MobileSync session still completes successfully with zero records. This is
not a transport timeout and must not be presented as an empty address book.

The GUI now queries the data-sync source before a Phone refresh. When iCloud is
reported, it shows an explicit explanation and offers vCard import into the
local workspace. This matches the reference manager's documented behaviour:
its embedded error message tells the user to disable iCloud Contacts before
retrying cable contact access. iPhoneMagic does not disable or alter that
account automatically.

The vCard route is the safe iCloud workflow: export from iCloud Contacts, edit
or compare in the local workspace, then import the final vCard back into
iCloud if the changes should reach the iPhone. Direct cloud-provider syncing
is a separate future adapter and must have its own credential and conflict
handling design.

## Remaining implementation work

- [x] Persist per-device/per-source Contacts anchors and reuse them for later sessions.
- Add explicit field-level choices for contacts changed on both sides.
- Add field-level merge choices for probable same-person matches and persist
  explicit keep-separate decisions.
- Add a separately confirmed iPhone duplicate merge/delete operation. The
  current operation deletes a selected duplicate copy; it does not infer which
  same-name person is safe to remove.
- Add rollback/safety-copy controls for destructive operations and test them on
  fixtures before enabling deletion.
- Add fixture tests for MobileSync record batches, identifier remapping,
  anchors, duplicates, and conflicts.
