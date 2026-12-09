# iPhoneMagic — user guide (0.1.0 test release)

iPhoneMagic manages an Apple iPhone from Linux over USB: music,
photos/video, and contacts, with no iTunes involved. This guide
covers installing, the Settings screens, and how each sync works.

## 1. Installing

```sh
sudo apt install ./iphonemagic_0.1.0_amd64.deb
```

`apt` installs everything the app needs at the same time:

- **usbmuxd** — the system service that talks to the iPhone over
  USB. It comes with everything required for automatic startup:
  its udev rules tag Apple USB devices so systemd starts the
  usbmuxd service **whenever you plug the phone in** — there is
  nothing to enable or configure yourself, and no group membership
  changes (the `/run/usbmuxd` socket is accessible to local users;
  the protection is the pairing/trust step on the phone itself).
  If the phone was already plugged in during installation and
  doesn't appear, unplug and re-plug it once so udev triggers.
- **ffmpeg / ffprobe** — used for artwork, HEIC/video metadata and
  video playback.
- Shared libraries (`libwayland-client`, `libasound`, …) are pulled
  in automatically as package dependencies.
- `xdg-desktop-portal` is recommended so the folder pickers work
  with your desktop's file dialogs.

iPhoneMagic itself installs no service and needs no system
changes beyond the above — the app connects to usbmuxd on launch,
and usbmuxd handles the phone from plug-in onwards. Launch it
from your desktop menu ("iPhoneMagic") or with `iphonemagic gui`.

**How the auto-start works.** Debian's `usbmuxd` package does not
use enable-at-boot: its service is *static*, and its udev rules
start it on demand — when an Apple USB device (`5ac/…`) is added
or bound, udev asks systemd to start `usbmuxd.service`
(`SYSTEMD_WANTS`). So "install the package" is the whole job;
there is no `systemctl enable` step for users to run, and the
service only runs while a device needs it. Two edge cases:

- Phone already plugged in during installation → unplug/replug
  once so udev fires.
- `usbmuxd.service` was masked/disabled by an administrator, or
  you're on a non-systemd init → start it manually once:
  `sudo systemctl start usbmuxd.service` (there is no SysV script
  in the Debian package), then replug the phone. Verify with
  `systemctl status usbmuxd` — it should show `active (running)`
  with a `/run/usbmuxd` socket present.

> The folder pickers use your desktop's file portal
> (`xdg-desktop-portal`, recommended by the package). If pickers
> don't appear, install your desktop's portal backend, e.g.
> `xdg-desktop-portal-kde` on KDE.

## 2. First connection

1. Connect the iPhone by USB, unlock it, and tap **Trust** on the
   "Trust This Computer?" prompt.
2. Open iPhoneMagic. The device card at the top of the left rail
   shows the phone model + iOS version and a green dot when
   connected.
3. If the phone doesn't appear: unlock the phone and re-plug it,
   check `systemctl status usbmuxd`, and make sure no other tool
   (e.g. libimobiledevice's `idevice_id`) is holding the device.

## 3. Settings

Open **Settings** (bottom of the left rail). Click
**Save settings** after changing anything — that's what writes
`~/.config/iPhoneMagic/settings.json`.

### Music card

- **Music folder** — your local music library on this computer.
  Required before music sync is enabled. The folder is scanned
  (tags read) for the local library view and sync planning.
- **Sync direction** — what the Music sync button does:
  - *One-way: computer to device* (default) — add local music to the phone.
  - *One-way: device to computer* — export phone music to Linux.
  - *Two-way* — both.
- Two status dots show whether `ffmpeg` and `usbmuxd` were found.
- The sync button stays disabled until a music folder is set **and**
  the backup acknowledgement (Safety card) is ticked.

### Photos card

- **Local photos directory** — where your local photo library lives
  on this computer; phone photos are pulled here by default.
- **Phone import folder** — where *pulled* phone photos go.
  Blank means "use the Local photos directory". Whatever you set,
  pulled photos are organised as `Photos/` plus `Albums/<album name>/`
  inside it.
- **Photo sync direction** — same three choices as music.
  Default is *Two-way*.

### Contacts card

- **Address-book source** — where contacts come from:
  - *Thunderbird* (supported): iPhoneMagic auto-detects your
    Thunderbird profiles and lists the actual address books found
    (e.g. Personal / Collected Addresses) with card counts.
  - *Mailcraft / Local*: recorded for a future wired import path
    (see Known limitations).
- **Address book** — pick the specific book to sync, or **Browse…**
  to a book file you choose yourself. The label under the picker
  confirms which file is in use and how many cards it holds.
- **Contact sync direction** — the default direction the Contacts
  wizard starts from; the wizard itself lets you tick the
  destinations (phone / Thunderbird) per run.
- **Merge mode**:
  - *Manual merge (review conflicts)* (default, recommended):
    strong matches (same UID, phone, or email) merge automatically
    and duplicate emails/phones are skipped; anything ambiguous —
    conflicting fields or name-only probable matches — is shown in
    the wizard for you to choose per pair.
  - *Auto merge*: conflicts and probable matches are resolved
    automatically without review.

### Safety card

- **"I have an independent backup…"** — tick this after making a
  backup of the phone (or at least confirming one exists) and
  testing on non-critical data. Music sync stays disabled until
  you do; the photos/contacts wizards also gate on it via their
  backup step. This is a promise to yourself, not a lock — the app
  cannot verify your backup.

### Advanced fields (settings.json only)

A few fields have no Settings-screen editor and are left blank for
99% of people: rustunes host name, a custom usbmuxd socket path, a
specific device UDID, the state directory, and an explicit ffmpeg
path. Edit `~/.config/iPhoneMagic/settings.json` directly if you
must (e.g. set `udid` when two iPhones are plugged in and music
sync targets the wrong one — leave it blank to mean "first USB
device"). Don't point `state_dir` elsewhere casually: it holds
the sync journal/snapshots, and moving it means starting fresh.

## 4. Where things live

| Path | What |
|---|---|
| `~/.config/iPhoneMagic/settings.json` | All settings on this page |
| `~/.config/iPhoneMagic/music-state/` | Music sync journal/snapshots, staged catalogue databases, caches |
| `~/.config/iPhoneMagic/photos-work/` | Photos sync state, staged Photos database + rotated backups, thumbnails/video cache |
| Your chosen folders | Local music library, local photos library, export destinations |

## 5. Music: syncing and exporting

**Browsing/playing.** The left rail separates *iPhone Library*
(what's on the phone: Songs / Albums / Artists / Recently played /
Top rated / On device) from *Local Library* (files in your Music
folder). Clicking a local track plays it in the built-in player;
the transport bar at the bottom controls playback and volume.

**Syncing** (rail → **Sync wizard**, or the Music card button):

1. **Choose** — confirm the direction and what to include.
2. **Preview** — the wizard computes the full plan first: what
   will be added to the phone, exported to Linux, or skipped,
   plus a device preflight check. Nothing is written yet.
3. **Sync** — after the backup acknowledgement, the transfer runs
   with progress and can be cancelled. Music writes go through
   Apple's ATC sync channel; the phone regenerates its own indexes,
   which is why this works where direct database edits don't.
   Sync is **additive**: tracks are added, never silently deleted.
   (Playlists you ask to remove are handled explicitly in the
   wizard; "Send to iPhone" on a local playlist syncs it too.)

After a sync, force-quit and re-open the Music app on the phone if
anything looks stale.

**Exports** (device → computer) write audio files to your chosen
export folder with tags preserved.

## 6. Photos & videos

**Browsing.** The rail shows *Phone Library* (everything in DCIM),
*Local Library* (your photos folder: All media / Photos / Videos),
and *Photo Albums*. The All / Photos / Videos filter chips above
the grid switch the view; counts always reconcile
(Photos + Videos = All media). Click a tile to inspect it; videos
play with sound. HEIC/HEIF stills and video posters are extracted
with ffmpeg.

**Syncing** (rail → **Sync wizard**, Choose → Preview → Sync,
same pattern as music):

- *Device to computer* pulls new phone items into your Local
  photos directory (`Photos/` + `Albums/<name>/`).
- *Computer to device* pushes new local files (JPEG/PNG, and
  HEIC/HEIF/MOV/MP4/M4V via the sync engine) into DCIM.
- *Two-way* does both. Probable duplicates are flagged in the
  preview for confirmation rather than silently skipped.
- **Push photos…** (Photos header) is a quick direct push dialog;
  note it currently only offers JPEG/PNG — use the wizard for
  HEIC/video pushes.

**Albums.** Create albums from the rail, drag photos onto an album
to add them, or use *Push and add to album* to push files straight
into a new/existing album. Deleting an album — or a photo from the
phone — is always explicit and confirmed. After pushes, force-quit
and re-open Photos on the phone to refresh its view.

## 7. Contacts: three-way sync

Contacts sync is a triangle: **desktop address book ↔ editable
workspace ↔ iPhone**. The workspace (left rail list) is the source
of truth on this computer; nothing touches the phone or
Thunderbird until you say so.

**Setup.** In Settings → Contacts, choose *Thunderbird* and pick
the actual address book (Personal, Collected Addresses, …) — the
picker shows live card counts from your profile.

**Importing.** In the Contacts section:

- *Refresh from Thunderbird* imports the selected book
  (read-only; your Thunderbird data is never modified by reading).
- *Refresh from iPhone* pulls the phone's contacts over live
  MobileSync.

**Editing.** Click a name in the rail list and the full form opens
immediately in the main pane — identity fields (prefix/first/
middle/last, nickname, organisation, department, job title,
birthday, phonetic names), labelled Phone and Email rows, Address
and URL lists, Notes, plus any extra fields preserved from import.
Everything is editable in place; the **Save contact** button turns
pink when you have unsaved changes. Phone/email labels are
dropdowns, but whatever label was on the phone (including custom
ones) is displayed and preserved untouched unless you actively
change it — labels round-trip to the phone. The
"Missing fields: …" line at the top shows at a glance what a
contact is lacking.

**Syncing to the iPhone.** *Sync to iPhone* (or the Contacts
**Sync wizard** in the rail) pushes workspace changes with the
merge rules from Settings: strong matches merge (duplicate
emails/phones skipped), conflicts and probable pairs wait for
your choice in Manual mode. Deleting is always explicit:
*Delete from workspace* keeps the phone copy;
*Delete from iPhone too* asks again before removing it on-device.

**Syncing back to Thunderbird.** *Sync to Thunderbird* writes the
workspace into the selected book additively (updates matched
cards, adds new ones, never deletes Thunderbird-only cards), with
a `.iphonemagic.bak` backup of the book written first. If
Thunderbird is running it will prompt you to close it first —
Thunderbird locks its address book while open, and the sync
refuses to run until it is closed.

## 8. Files

A plain AFC browser for the few locations iOS exposes (quick
paths: root, photos, media library, music pool). Set **Pull to**
to a local folder and *Pull* copies the selected item there.
(See Known limitations for the Push button in 0.1.0.)

## 9. Backup tab

The greyed-out **Backup** tab at the top is reserved for the next
feature — full iPhone backup to your Linux machine. Hovering it
says "Coming next". It does nothing yet.

## 10. Troubleshooting

- **Phone not detected** — unlock the phone, tap Trust, try
  another cable/port, check `systemctl status usbmuxd`. If the
  service is inactive, replug the phone (udev starts it); if it
  was masked, `sudo systemctl start usbmuxd.service` after
  unmasking. See "How the auto-start works" in §1.
- **ffmpeg dot is red in Settings** — install ffmpeg
  (`sudo apt install ffmpeg`, though the .deb already requires it)
  or set its path in `settings.json`.
- **Sync button/wizard blocked** — read the blocking reason in the
  wizard preview: usually a missing folder, the backup
  acknowledgement, a failed device check (re-run *Check device*),
  or Thunderbird still open (contacts write-back).
- **Music synced but not visible on the phone** — force-quit and
  re-open Music on the phone; make sure the sync reached the end
  (cancelled syncs leave the library as it was).
- **Wrong phone targeted with two phones attached** — set `udid`
  in `settings.json` to the intended phone's UDID
  (`idevice_id -l` lists them) and restart the app.
- **Folder pickers don't appear** — install a portal backend
  (`sudo apt install xdg-desktop-portal-kde` on KDE,
  `xdg-desktop-portal-gtk` elsewhere).

## 11. Known limitations (0.1.0)

- **Security PR1 pending:** staged database copies under `/tmp`
  use default permissions — fine on single-user machines, treat
  as debt on shared ones. State under `~/.config/iPhoneMagic`
  should be `0700`/`0600`; hardening is tracked.
- **Files → Push** button currently cannot work (its local-path
  field was never wired); browsing and Pull work. Tracked.
- **Mailcraft / Local contacts sources** are picker options but
  the exported-file import path isn't wired yet — use Thunderbird
  for desktop contacts sync in 0.1.0. Tracked.
- **Phone-side playlists** are not mirrored into the Playlists
  view yet; local playlists are stored as file paths, so moving
  your music folder orphans them.
- **Contacts empty state** (no book selected) has a layout overlap
  between the heading and action buttons.
- The **direct Push dialog** in Photos only offers JPEG/PNG;
  HEIC/video pushes go through the sync wizard.
