# Xilisoft iPhone Magic Platinum v5.7.41 — RE Analysis

**Goal:** Linux implementation for music/contacts transfer to iPhone.
**Target:** `x-iphone-magic-platinum.exe` (NSIS installer, 81 MB, SHA-256 `afb8f24b...7b2acf`)
**Extracted to:** a local, ignored `installer-contents/` directory (1524 files, ~200 MB)

## Architecture (from extraction + REA PE import analysis)

- Installer: Nullsoft (NSIS) self-extracting archive
- GUI: Qt4 (QtGui4/QtCore4/QtWebKit4)
- Media conversion: bundled ffmpeg (avcodec/avformat/avutil)
- Device engine: `ipodmanager.exe` (12.4 MB) → imports `RWiPhone0.dll` (51 funcs)
- **iPhone transport: `RWiPhone0.dll`** — dynamically `LoadLibrary`s Apple's
  `drivers\iTunesMobileDevice.dll` and calls the classic AFC API by name:
  `AFCConnectionOpen`, `AFCFileRefRead/Write/Seek`, `AFCDirectoryCreate`,
  `AFCGetFileInfo`, `AFCRenamePath`, etc. (resolved via GetProcAddress — absent
  from the static import table; only KERNEL32/WS2_32/QtCore4 statically linked)
- Vendor also ships their own build of **libimobiledevice-win32**:
  `idevicebackup2.exe` (PDB: `D:\JenkinsWorks\IPM_imobiledevice\...`,
  homepage string `github.com/libimobiledevice-win32`) and `plutil.exe`

## Protocol map (strings evidence from RWiPhone0.dll)

Lockdown services requested:
- `com.apple.afc` — media jail (/iTunes_Control/...)
- `com.apple.afc2` — root FS (jailbreak-era)
- `com.apple.mobilesync` — Contacts / Calendars / Notes / Bookmarks
- `com.apple.mobile.data_sync`, `com.apple.mobile.file_relay`,
  `com.apple.mobile.notification_proxy`, `com.apple.disk_usage`

Sync-state files written on device:
- `/iTunes_Control/Sync/Media/Sync_%08X.plist` (+ `.cig`), Ringtones variant
- `/Photos/Sync/PhotoLibrary.plist`, `/Books/Sync/Books.plist`
- Lock files `/com.apple.itunes.lock_sync`, `/com.apple.itunes.syncing`
- Signals `com.apple.itunes-mobdev.sync{WillStart,DidStart,DidFinish}` via
  notification proxy; honours `Is{Contacts,Calendars,Notes,Bookmarks}SyncedWithICloud`

## Ghidra deep-dive (REA snapshot, 1367 procedures)

Snapshot: a local, ignored `rwiphone.snapshot` file (image base 0x10000000,
.text 0x10001000–0x1002f000, 813 strings, 1367 procedures).

**Cryptographic content search (regex AES|SHA|MD5|RSA|FairPlay|grappa|SGN|
signature|hmac|crypt over all analyzed strings): 3 hits, all identical:**

- `0x10030a54` "Warning:load ATHostConnectionGetGrappaSessionId error!"
- `0x10030a8c` "ATHostConnectionGetGrappaSessionId"
- `0x10031bf0` "ATHostConnectionGetGrappaSessionId failed"

"Grappa" is Apple's AirTraffic pairing-session API — and even that is a call
*into* Apple's `AirTrafficHost.dll`, not local crypto. **RWiPhone0.dll contains
zero cryptographic code of its own**: no AES/SHA/RSA/FairPlay/HMAC
implementations, no key material, no signing logic.

Sync entry points exposed to the host app: `RWIP_Sync_Start`,
`RWIP_Sync_Finish` (plus `\sync_log.log` device-side logging).

## Correction (2026-11-25, after vendor-support research)

The analyzed build IS current: Xilisoft's latest release is 5.7.41 Build
20230410 — the same binary analyzed here (internal DLLs dated Apr 10 2023).
Vendor claims support through iOS 17 / iPhone 11–15 series. Third-party tools
(iMazing, WALTR PRO, CopyTrans) demonstrably write the native Music app
library on modern iOS today. The earlier "signed-database wall makes it
impossible" claim was wrong — a working mechanism exists and ships in this
very binary (see below). App requires Apple iTunes/Mobile Device Support
installed, i.e. it drives Apple's DLLs for transport.

## Modern library-write mechanism (strings evidence, ipodmanager.exe)

The music/contacts engine lives in `ipodmanager.exe` (12.4 MB, Qt4, C++
symbols intact — RTTI/Rich names visible):

- `IPhoneSqlite::MakeHashedSqliteDB` — constructs the hashed SQLite DB
- `genSha1FromLocationsItdb` — SHA-1 integrity hash over
  `/iTunes_Control/iTunes/iTunes Library.itlp/Locations.itdb`
- `SqliteDBExecute`, `itunesDBPidHi/PidLo`
- File set: `iTunesDB`, `iTunes Library.itlp/{Library,Dynamic,Locations}.itdb`
  (+ `.cbk`), `MediaLibrary.sqlitedb{,-shm,-wal}`,
  `MediaLibrary-artwork.data`
- Device capabilities plist incl. `rbsync` base64 blob, FairPlayDeviceType,
  KeyTypeSupportVersion, RBRequestVersion — the modern (r)bsync handshake
- Contacts: `ContactHandler::LoadFromSqliteDb`,
  `/var/mobile/Library/AddressBook/AddressBook.sqlitedb`,
  `AddressBookImages.sqlitedb`

RWiPhone0.dll additionally resolves the full AMDevice* API surface from
Apple's iTunesMobileDevice.dll at runtime (AMDeviceStartService,
AMDevicePair/ValidatePairing, AMDeviceCopyValue/SetValue,
AMDeviceStartSession/StopSession, …) and creates
`/iTunes_Control/iTunes/{iTunesControl,iTunesLock,iTunesPrefs}` sync locks.

## Decompiled algorithms (Ghidra pseudocode, ipodmanager.exe)

Addresses are file-image VAs (image base 0x400000). Noise from Qt logging elided.

### SHA-1 primitive confirmed

- `FUN_00823870(buf, len, out20)` — init/update/final wrapper; writes 20-byte digest.
- `FUN_0083e0c0(state)` — init vector `67452301 EFCDAB89 98BADCFE 10325476 C3D2E1F0`
  → **standard SHA-1**, no salt, no custom constants.

### `IPhoneSqlite::MakeHashedSqliteDB` — `FUN_007b4640` @ 0x7b4640 (544 lines)

The hash-bag writer for the `.itlp/.itdb` set:

1. `mode = FUN_0077f170()`; lib version 4 → header byte `'M'` (0x4D), else `'B'` (0x42)
2. Build device path via `this+0x94` base + name; `FUN_007855c0()` selects the media
   jail root (`/iPod_Control/iTunes/` vs `/iTunes_Control/iTunes/`)
3. fopen target file (via `FUN_007855e0`), `fseek/END ftell`, read whole file, fclose
4. `n = filesize >> 10` (1024-byte blocks); `alloc((hdr + n*20) * 2)` scratch
5. Loop: `SHA1(file[i*0x400 …])` → `out[hdr + i*20 …]` (20 bytes per block)
6. `memcpy(out + hdr + n*20, out, hdr + n*20)` (duplicate copy for hex staging)
7. Final `SHA1(per-block hash array)` → digest written at `out[hdr-20 … hdr]`
8. `memcpy(out, &header, hdr - 20)` — header from `FUN_0077ef80` (see below)
9. Reopen file, `fwrite(out, 1, hdr + n*20)` → file becomes
   `[header (hdr−20)][final SHA1 (20)][per-block SHA1s (n×20)]`

Device-version gates inside: fw codes `0x11`/`0x12` (17/18) and `0x2713` (10003) /
`0x2afa` (11002) select the alternate path `FUN_008239d0` / `FUN_008302a0` (older
'B' generation devices).

### Hash header builder — `FUN_0077ef80`

- Zeroes a 48-byte struct, then parses the **device capabilities plist** (already in
  memory at `this+0x4`): `strstr(">FireWireGUID<")` → `strstr("<string>")` →
  `strstr("</string>")`, expecting exactly 16 chars (0x10).
- The FireWireGUID (device USB serial) is mixed into the hash header — the classic
  libgpod-style binding of the library to one physical device. Modern-iPhone branch
  (when `FUN_007855c0() != 0`) continues differently at `LAB_0077f0d2`.

### MediaLibrary path builder — `FUN_007e1510` @ 0x7e1510 (606 lines)

- `FUN_007855c0()` → root `/iPod_Control/iTunes/` (old) vs `/iTunes_Control/iTunes/`
- Builds `<root>/iTunes Library.itlp/… ` + `"MediaLibrary.sqlitedb"`, then
  `RWIP_IsFileExist()` (RWiPhone0.dll export) to check for an existing library.
- Path strings are `QString::fromUtf8`/`toUtf8` round-tripped before RWIP calls.

### Practical takeaway for the Rust port

The "crypto wall" reduces to: **plain SHA-1 over 1024-byte blocks + a header seeded
from the device FireWireGUID**. No FairPlay key exchange is performed in-process for
the library write (the `rbsync` blob strings relate to the capabilities plist
handshake, not local signing). Everything needed is reproducible in Rust with
`sha1` + plist parsing + rusqlite.

## Device ground truth (iPhone 12 Pro, iOS modern, 2026-11-25)

Mounted via `ifuse` after `idevicepair validate` (the device identifier is intentionally
omitted from this public write-up):

- **No `iTunes Library.itlp` exists on this device.** The itlp/Locations.itdb
  hash-bag scheme is the *legacy device* path in ipodmanager.exe. On modern iOS
  the native library is `/iTunes_Control/iTunes/MediaLibrary.sqlitedb` alone.
- A local device snapshot was saved outside the public source tree (db + -shm + -wal).
- Schema (38 tables): `item`, `item_extra`, `item_stats`, `item_artist`,
  `album_artist`, `album`, `composer`, `genre`, `sort_map`, `base_location`,
  `container`/`container_items` (playlists), `entity_revision`, `entity_changes`,
  `_MLDatabaseProperties`, …
- Current DB holds 588 items, **all Apple Music cloud rows** (media_type=8,
  media_kind=1, no location/file_size). ~10.9k deleted item revisions in
  `entity_revision` — a local library existed and was removed.
- `/iTunes_Control/Music/Iany/*.mp3` (33-hex names, mtime 2026-09-07) = files the
  Windows app wrote; now orphaned. **"Iany" is Xilisoft's custom base_location
  folder** (Apple's own writer uses F00–F19; the `base_location` table is
  pre-seeded with F00–F4x rows by iOS).
- `db_info` has `bib BLOB, rib BLOB` columns; dates are Mac epoch (s since 2001).
- Mount root shows the sync locks the app honours: `com.apple.itunes.lock_sync`.

## Modern music-write recipe (SQL strings from ipodmanager.exe)

Exact statements (address = string VA; `%%q` = escaped string arg, `?1` = bound
grouping_key). **Legacy-schema variants (track_artist/genre_map/location tables)
exist for old devices — ignore those; these match the modern device schema:**

```sql
-- 0xd2a1a8  storage folder(s)
insert into base_location (base_location_id, path) values (%s,'%q')

-- 0xd29900  per-name sort entries (needed for list ordering)
insert into sort_map (name,name_order,name_section,sort_key) values ('%q',%s,%s,?1)

-- 0xd2a010 / 0xd29f10 / 0xd2a0d4 / 0xd2a818 / 0xd2a330  metadata entities
insert into item_artist (item_artist_pid,item_artist,sort_item_artist,grouping_key,
    representative_item_pid) values (%s,'%q','%q',?1,%s)
insert into composer (composer_pid,composer,sort_composer,grouping_key,
    artwork_cache_id) values (%s,'%q','%q',?1,0)
insert into genre values (%s,'%q',?1,0,%s)
insert into album_artist values (%s,'%q','%q',?1,0,%s,%s)
insert into album (album_pid,album,sort_album,album_artist_pid,
    representative_item_pid,grouping_key,artwork_cache_id,user_rating,
    all_compilations) values (%s,'%q','%q',%s,%s,?1,%s,%s,%s)

-- 0xd2dd40  the track row (26 columns)
insert into item (item_pid,media_type,title_order,title_order_section,
    item_artist_pid,item_artist_order,item_artist_order_section,
    album_pid,album_order,album_order_section,
    album_artist_pid,album_artist_order,album_artist_order_section,
    composer_pid,composer_order,composer_order_section,
    genre_id,genre_order,genre_order_section,
    disc_number,track_number,location_kind_id,episode_sort_id,
    store_link_id,category_id,base_location_id) values (...)

-- 0xd2cfd8  full variant (audio metadata)
insert into item_extra (item_pid,disc_count,artwork_cache_id,track_count,
    location_type,date_created,file_size,media_kind,year,content_rating,
    remember_bookmark,exclude_from_shuffle,bit_rate,title,sort_title,location,
    comment,grouping,total_time_ms,sample_rate,duration,
    gapless_heuristic_info,gapless_encoding_delay,gapless_encoding_drain,
    gapless_last_frame_resynch,audio_format) values (...)
-- 0xd2d8e0  minimal variant (disc_count..total_time_ms only)

-- 0xd2ce48
insert into item_stats (item_pid,has_been_played,date_played,play_count_user,
    user_rating,is_downloading) values (%s,%s,%s,%s,%s,%s)

-- playlists: 0xd2a208 container, 0xd2bce4/0xd2cd04 container_items
insert into container (container_pid,name,name_order,is_hidden) values (%s,'%q',%s,%s)
insert into container_items values (%s,?1)
```

**Inferred write order:** base_location → sort_map/genre/composer/item_artist/
album_artist/album → item → item_extra → item_stats (→ container/container_items
for playlists). Pids are 63-bit randoms (`itunesDBPidHi/PidLo`). Path of a track =
`base_location.path + '/' + item_extra.location`. No entity_changes INSERT string
exists — change pickup is presumably via the sync notifications
(`com.apple.itunes-mobdev.syncDidFinish` + lock files), not revision rows.

## M0 RESULT: VALIDATED (2026-11-25, iOS 26.3.1)

The repair worked — **all linked tracks play in the native Music app** after a
reboot. Definitive proof of the project's core premise:

- External writes to `/iTunes_Control/iTunes/MediaLibrary.sqlitedb` via AFC/ifuse
  are **accepted by iOS 26's Music app**. No FairPlay, no signature, no
  `entity_revision` bump, no sync notifications required.
- Working push procedure: modify a pulled copy → `wal_checkpoint(TRUNCATE)` +
  `VACUUM` → copy over the mounted file → **delete the stale `-wal`/`-shm`** →
  unmount → reboot phone (or force-close Music).
- Matching: strict normalized title+artist linked 410/411 files (1 miss =
  emoji-mangled YouTube-rip title). Tool: `iphonemagic repair --music-dir … --db …
  [--apply]`.

## M1 RESULT: VALIDATED (2026-11-25, iOS 26.3.1)

User-confirmed: folders of local music uploaded as playlists via the Rust tool
appear and play in the native Music app after a reboot.

**Transport:** 100% Rust (usbmuxd → lockdown → AFC via the `idevice` crate).
No libimobiledevice/ifuse dependency.

**Write-safety incident and fix:** pushing the DB by in-place truncate +
`-wal`/`-shm` deletion while `medialibraryd` is live causes SQLite corruption —
the daemon responds by **wiping the entire library** (observed: 0 items left,
fresh `_MLDatabaseProperties` UUID, `entity_revision` reset to 1; iCloud
re-syncs rows when Music next opens online, files survive). M0 survived the
same push only because the daemon loaded the file cold after reboot. The safe
protocol (commit 57870f8): write a sibling temp file → **AFC `rename`** over
the DB → remove the sidecars. A live daemon keeps its open fds on the old
inode and stays consistent; the new file is loaded at the next open. Reboot
promptly after every push and don't open Music in between.

**Schema corrections vs the Xilisoft INSERT strings** (live schema wins):
`item` has no `location_kind_id`; `item_extra` uses `date_modified` (no
`date_created`); playlist membership is `container_item` (own random pid,
`container_pid`, `item_pid`, 0-based `position`) not `container_items`.

**Sort system (reverse engineered):** `sort_map` maps every distinct name to
`name_order = (1-based rank in sort_key byte order) << 32` (low 32 bits always
zero on-device — free space for midpoint inserts) and `name_section`
(first letter a–z → 0–25, digit → 26, other/empty → 27). `sort_key` =
`0x30` + per-letter primary weights (`A = 0x2B`, +2 per letter, case-folded;
digits/punctuation carry no primary weight) + a secondary tail. Entity tables
store no orders — `item.title_order` / `item.item_artist_order` (and
`container.name_order`) are `sort_map` lookups; album/genre orders stay 0/27
even in Apple's own rows. Implemented in `src/sortkeys.rs`; new names insert
by midpoint so existing ordering is preserved exactly.

**Tag pipeline:** id3 for mp3, mp4ameta for m4a; untagged YouTube-rip
filenames parsed as "Artist - Title" or "Title ｜ Artist" with
"(Official Video)"-style bracket junk stripped. Big compilation m4as carry
correct multi-hour durations.

Known gaps: mp3s without TLEN show 0:00 until played; a file named
"Title - Artist" (What A Beautiful Name) gets swapped.

## No-reboot reload: VALIDATED (2026-11-25)

Posting the iTunes sync lifecycle over `com.apple.mobile.notification_proxy`
(Xilisoft's `AMDPostNotification` mechanism) makes iOS pick up DB writes with
**no reboot and no app restart** — the test playlist appeared in an
already-open Music app seconds after the push:

1. `com.apple.itunes-mobdev.syncWillStart` → `syncLockRequest` → `syncDidStart`
2. do the work (upload files, atomic-rename the DB)
3. `com.apple.itunes-mobdev.syncDidFinish`

All write commands (`add`, `remove`, `playlist`, `push-db`) wrap their work
in this lifecycle (commit 6d9646c). No lock files, no rbsync blob, no extra
services needed — the three notifications are sufficient.

## Conclusion


The app speaks the **standard Apple usbmuxd → lockdown → AFC + mobilesync
protocol** on the wire — the transport is fully covered by `usbmuxd` +
`libimobiledevice` (already installed). What is NOT off-the-shelf is the
layer above it: the library-database construction/hashing sequence in
`ipodmanager.exe` (`MakeHashedSqliteDB`, `genSha1FromLocationsItdb`, the
rbsync handshake). That sequence is the porting target for a Rust/Linux
implementation that writes the native Music app library on modern iOS.
Ghidra snapshots: `rwiphone.snapshot` (done), `ipodmanager.snapshot` (12 MB
Qt exe — deep analysis of the named C++ methods is the next phase).

## Linux workflow equivalents

- Pair/trust:      `idevicepair pair`
- Device info:     `ideviceinfo`
- Mount media:     `ifuse ~/iPhone` (AFC jail; copy music files)
- Raw AFC ops:     `afcclient`
- Backup (contains AddressBook): `idevicebackup2 backup ~/iPhoneBackup`
- Contacts push: modify backup AddressBook sqlite + `idevicebackup2 restore`

## Xilisoft photo-push mechanism (task #17, REA Ghidra, 2026-11-26)

Question: does Xilisoft trigger *phone-side* thumbnail generation (a hidden
"point in the phone"), the way our sync notifications reload the Music app?

**Answer: no.** Xilisoft avoids phone-side thumbnail generation entirely —
it targets the **legacy iTunes photo-sync path** and pre-generates
thumbnails **on the PC**:

1. Writes image files to `/PhotoData/Sync/` (the pre-iOS-5 iTunes
   photo-sync location) — NOT `/DCIM`.
2. Generates `.ithmb` thumbnail containers PC-side and uploads them,
   including the on-device `/PhotoData/Thumbnails/120x120.ithmb`
   (FUN_004225b0) and PC-side "iPod Photo Cache" files
   (`Photos\Thumbs\F%d_1.ithmb`, `Temp.ithmb` — FUN_007c8ba0/007cb290/007ccf10).
3. Builds a changes **plist** (FUN_007acef0: UUID arrays, itemType dicts,
   subclass uints, target GUID `00000000-0000-0000-0000-000000000064` —
   iTunes-era PhotoDataChanges.plist style; the literal filename never
   appears in the binary) and commits via FUN_007b2340, which first runs
   `update Z_PRIMARYKEY set Z_MAX=%d where Z_NAME='AdditionalAssetAttributes'/
   'GenericAsset'/'GenericAlbum'` through SqliteDBExecute and delivers the
   plist through FUN_00830e20 into a QByteArray (branch on RWIP_IOS5_SYNC).

**Why this cannot be the modern answer:** `.ithmb` is the legacy
iTunes/iPod format. iOS 26 stores per-asset thumbnails generated by
`assetsd`; the legacy `/PhotoData/Sync` + shared-ithmb layout is gone.
Our validated approach (write files to `/DCIM/100APPLE`, Photos.sqlite
surgery with all INTEGER state columns explicit 0, atomic-rename push,
sync notifications over `com.apple.mobile.notification_proxy`) is the
modern equivalent. The ~1 minute of gray tiles while `assetsd` generates
thumbnails is inherent daemon behavior, not a missing trigger.

**Z_PRIMARYKEY note:** our `photopush.rs` already maintains
`Z_PRIMARYKEY.Z_MAX` for all four entities (`next_pk`/`bump_pk` in
`insert_photos`); Xilisoft's `update` statements are era-equivalent
('GenericAsset'/'GenericAlbum' vs our 'Asset'/'CloudMaster'). Nothing to
port. The Music DB is not Core Data (no Z% tables in
the local device snapshot), so this concern is photo-only.

Verdict: **investigated, nothing to port.** Modern path already validated
in M3.

---

## Contacts: live mobilesync protocol (com.apple.mobilesync)

Xilisoft does NOT read contacts from the backup. It opens the
`com.apple.mobilesync` lockdown service and runs the classic DL*/SD*
device-link sync protocol live — the same protocol iTunes uses for a
tethered Contacts sync. Verified from libimobiledevice's `mobilesync.c` /
`dls.c` plus the wire trace in libimobiledevice issue #864. Implemented in
`iphonemagic/src/mobilesync/` (client + record mapper), CLI:
`contacts`, `contacts-probe`, `contacts-list`, `contacts-apply`.

### Transport and handshake

- Framing: 4-byte big-endian length + binary plist payload.
- Version exchange: device sends `["DLMessageVersionExchange", maj, min]`;
  host answers `["DLMessageVersionExchange", "DLVersionsOk", 400]`; device
  sends `["DLMessageDeviceReady"]`.
- Session start:
  `["SDMessageSyncDataClassWithDevice", "com.apple.Contacts", "---",
  <timestamp-style computer anchor>, <computer_data_class_version>,
  "___EmptyParameterString___"]`.
  **computer_data_class_version = 106** is what the device accepts.
  Accepted → `["SDMessageSyncDataClassWithComputer", class, dev_anchor,
  echo_anchor, sync_type (idx 4), 106 (idx 5), EMPTY]`.
  Refusal/cancel reason is index 2.

### Read phase

`SDMessageGetAllRecordsFromDevice` → loop of
`SDMessageProcessChangesFromDevice` (entities dict at index 2, "more" bool
at index 3), host acks each batch with
`SDMessageAcknowledgeChangesFromDevice` until more=false. Then the device
sends `SDMessageDeviceReadyToReceiveChanges` announcing the write phase.

### Write phase (batch dance from the verified trace)

1. Host sends `["DLMessagePing", "Preparing to get changes for device"]`.
2. Batch 1: contact records via `SDMessageProcessChanges`, more=true →
   device answers `SDMessageRemapRecordIdentifiers` (temp id → real id).
3. Batch 2: child records (phone/email/url/address), more=false → remap.
4. Batch 3: ALWAYS an empty entities dict with more=true → remap comes
   back as the EMPTY marker string.
5. `SDMessageFinishSessionOnDevice` → `SDMessageDeviceFinishedSession` →
   `["DLMessageDisconnect", "All done, thanks for the memories"]`.

### Record format

- Entities are keyed by decimal-string ids. Contact = one record
  `{RecordEntityName:"com.apple.contacts.Contact",
  "display as company":"person"|"company", <14 lowercase scalar keys>}`.
- Phone/Email/URL/Address are SEPARATE child records, e.g.
  `{RecordEntityName:"com.apple.contacts.Phone Number",
  "contact":["<parent id>"], "type":"mobile", "value":"..."}`. Labels
  appear either plain (`mobile`, `home`) or as `_$!<Mobile>!$_`.
- Address fields spread across `street`, `street 2`, `city`, `state`,
  `zip`/`postal code`, `country` keys of a
  `com.apple.contacts.Postal Address` child.
- Device ids: contact `"8247"`, child `"3/8247/0"`. New records use temp
  integer ids > the highest id seen in the read phase (we use last+100000);
  child records reference the parent's TEMP id even though the remap
  arrives between batches.

### Tethered-sync gate

The device refuses tethered Contacts sync unless lockdown domain
`com.apple.mobile.tethered_sync` contains
`Contacts → {DisableTethered: false, SyncingOS: "Windows"}`. A missing
domain counts as disabled (device default). `contacts-probe` only reports
the state; `contacts-apply` auto-enables it (persisted device state, with
a stderr notice).

### Our write scope (v1)

- added: full support (contact record + entries as child records).
- updated: scalar fields only; entries skipped with a warning.
- deleted: explicit root-and-child MobileSync deletion supported; never inferred
  from a missing Local record.
- Unknown child entities are preserved on read (Kind::Other); Kind::Other
  entries bail on write.
- Addresses use the app-wide labeled format
  (`st=...;st2=...;city=...;state=...;zip=...;country=...`), mapped onto
  the mobilesync street/"street 2"/city/state/zip/country keys.

Pending: live verification on the iPhone 12 Pro (iOS 26) — phone was
away during development.
