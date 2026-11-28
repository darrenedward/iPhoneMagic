# iPhoneMagic — Linux ↔ iPhone transfer

Music and photos between Linux and a modern iPhone (tested: iPhone 12 Pro,
iOS 26.3.1), written from a reverse-engineering of Xilisoft iPhone Magic
Platinum's device protocol. Pure Rust transport (usbmuxd → lockdown → AFC),
no libimobiledevice or ifuse needed. Writes to the native Music app library
and reloads it live — no reboot, no app restart.

See `ANALYSIS.md` for the full reverse-engineering write-up.

## What's included

| Piece | What it is |
|---|---|
| `iphonemagic/` | CLI tool — the engine (add/remove/list/export music, playlists, photo import, contacts import/export, DB repair) |
| `gui/` | Tauri desktop app wrapping the CLI (Music, Photos and Contacts tabs, native file dialogs) |

## Installing the desktop app (Debian/Ubuntu/Kali)

Install the `.deb` from `gui/src-tauri/target/release/bundle/deb/`:

```
sudo apt install ./iPhoneMagic_0.1.0_amd64.deb
```

The package bundles both the GUI and the `iphonemagic` CLI engine, so a
single install is enough.

### Runtime dependencies

The `iphonemagic` engine itself is fully self-contained Rust (static SQLite,
no shared libraries beyond libc). The phone link and the GUI need:

```
sudo apt install usbmuxd libwebkit2gtk-4.1-0 libgtk-3-0 libayatana-appindicator3-1 librsvg2-common
```

- `usbmuxd` — the daemon that multiplexes USB traffic to the phone; it must
  be running (on systemd distros it socket-activates when you plug in)
- `libwebkit2gtk-4.1-0`, `libgtk-3-0`, `libayatana-appindicator3-1`,
  `librsvg2-common` — GUI runtime libraries

The `.deb`'s own `Depends:` field (check with `dpkg-deb -I <deb>`) covers
the GUI libraries automatically; `usbmuxd` is the one thing to make sure is
present, plus membership in the `plugdev` group if your distro restricts
access to the usbmux socket:

```
sudo usermod -aG plugdev $USER   # log out/in afterwards
```

## Branding

The reusable logo, wordmarks, app mark, GitHub avatar, and 1280 × 640 social
preview live in [`branding/`](branding/). See its [brand pack guide](branding/README.md)
for the palette, variants, and clear-space guidance.

## Building from source

```
# build deps
sudo apt install libwebkit2gtk-4.1-dev libssl-dev libcurl4-openssl-dev \
                 libayatana-appindicator3-dev librsvg2-dev libxdo-dev \
                 cargo nodejs npm

# engine
cd iphonemagic && cargo build --release

# GUI (also stages the CLI as a sidecar and bundles the deb)
cd ../gui && npm install && npx tauri build
```

## Using the CLI directly

```
iphonemagic pair                                   # trust/pair the phone
iphonemagic list                                   # phone music library
iphonemagic add --playlist Mix ~/Music/some-folder # upload + playlist
iphonemagic remove "some title" --yes              # delete from phone
iphonemagic export --out ~/from-phone              # pull music to PC
iphonemagic photos --list                          # camera roll listing
iphonemagic photos --out ~/Pictures/iphone         # import camera roll
iphonemagic photos --albums                       # list user albums and memberships
iphonemagic photos --album-create "Trips"          # create a phone album
iphonemagic photos --album-add 920 --file /DCIM/100APPLE/IMG_0001.JPG
iphonemagic contacts --out ~/ContactsBackup        # contacts -> vcf + csv
iphonemagic local --artwork ~/Music                 # audit embedded artwork
iphonemagic artwork --apply ~/Music                 # repair confident matches
```

The GUI audits the selected music folder automatically. It never replaces
existing embedded artwork; use **Find missing artwork** in the Local music
tab to look up confident matches and embed the downloaded cover into the
local MP3/M4A before syncing it to the phone.

The normal GUI Phone and Sync contact views use the live MobileSync Contacts
data class. The explicit `contacts` CLI command is the separate full-backup
and export path, producing local JSON plus vCard, CSV, LDIF, and Outlook-style
CSV files. The GUI detects Thunderbird profiles through portable XDG paths and
imports `abook.sqlite` read-only. Mailcraft is detected when present; use its
vCard or Outlook CSV export rather than modifying its private mailbox file. See
[`CONTACTS_SYNC_DESIGN.md`](CONTACTS_SYNC_DESIGN.md) and
[`CONTACTS_TODO.md`](CONTACTS_TODO.md) for provider and sync boundaries.

The first iPhone contacts backup is a full backup and needs the phone
**unlocked the whole time** — set Auto-Lock to *Never* for it (Settings →
Display & Brightness → Auto-Lock). Later runs are incremental and finish in
seconds. Backups need roughly the phone's data size in free disk space.

After any library write, just open Music on the phone — the sync
notification makes iOS pick it up within seconds. Avoid force-killing the
app mid-write; the tool pushes the database atomically (temp file + rename),
so a live daemon stays consistent.
