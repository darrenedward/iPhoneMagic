<p align="center">
  <img src="assets/logo.svg" alt="iPhoneMagic logo" width="132">
</p>

<h1 align="center">iPhoneMagic</h1>

<p align="center">
  <strong>Your iPhone, managed from Linux — no iTunes required.</strong>
</p>

<p align="center">
  <a href="https://github.com/darrenedward/iPhoneMagic/actions/workflows/build.yml"><img alt="Build status" src="https://github.com/darrenedward/iPhoneMagic/actions/workflows/build.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
  <img alt="Platform: Linux" src="https://img.shields.io/badge/platform-Linux-lightgrey.svg">
  <img alt="Language: Rust" src="https://img.shields.io/badge/language-Rust-orange.svg">
</p>

---

**iPhoneMagic is a native Linux app for people who use an iPhone but
don't want to live in iTunes, Finder, or a Windows VM to manage it.**
Browse, play, and sync music, photos, and contacts between your
iPhone and your Linux desktop over USB — in pure Rust, with a
deliberately boring safety model: syncs are additive, writes are
backup-first, and the app never edits your phone's library databases
directly (iOS regenerates its own indexes when the sync engine
commits through Apple's ATC protocol).

It's built for the growing number of people running Linux as their
daily driver who still carry an iPhone — and it's built in the open,
with contributors welcome. See [CONTRIBUTING.md](CONTRIBUTING.md).

<p align="center">
  <img src="reference/screenshots/new-music.png" alt="Music section" width="820">
</p>

## Features

| Section | What it does |
|---|---|
| **Music** | Browse the phone library (songs, albums, artists, playlists, artwork), play local files natively, and sync music **to** the phone through the proven rustunes ATC engine — additive, journaled, verified by read-back. |
| **Photos** | Browse the whole DCIM library — photos *and* videos shot on the phone — with albums, previews, and playback. Push/pull sync via the same wizard pattern as music, backup-first. |
| **Contacts** | Linux-first three-way sync: desktop address book (Thunderbird, Mailcraft export) ↔ editable workspace ↔ iPhone (live MobileSync). Manual merge by default: strong matches merge automatically, conflicts wait for your choice. Write-back to Thunderbird with backup. |
| **Files** | A plain AFC file browser for the few places iOS exposes. |
| **Settings** | Per-section folders/directions, merge mode, ffmpeg/usbmuxd detection, and the safety gates (backup acknowledgements, fail-closed preflight). |

## How it works

No cloud, no account, no network server: everything runs locally
and talks to the phone over USB through the system `usbmuxd`
(pairing/trust is handled by your distro's usbmuxd, as with any
Linux iOS tool).

**Connection layers**

- **ios-core** — lockdownd + AFC file conduit. Used to list/pull
  files and to stage copies of the phone's databases locally.
- **rustunes / music-protocol** (vendored, MIT) — the ATC music
  sync engine. It opens its own usbmuxd provider and speaks
  `com.apple.atc` to the phone.
- **idevice** — MobileSync (`com.apple.Contacts`) for live contacts.
- **ffmpeg/ffprobe** (external) — HEIC/video metadata, thumbnails,
  and video decode. **rodio/symphonia** — in-process local playback.

**Music.** Reading pulls `MediaLibrary.sqlitedb` (+ WAL) and
`iTunesCDB` over AFC into a local staging area, normalizes them
off-device (repairing sentinel/duplicate rows the phone tolerates
but strict readers reject), and reads the catalogue locally —
the phone's databases are never edited. Writing goes through the
rustunes engine: it syncs over the ATC channel and the phone's own
daemon regenerates its indexes, which is the only way tracks
reliably appear in Music.app. Sync is additive-only, journaled,
and verified by reading the catalogue back afterwards.

**Photos.** The DCIM library is listed over AFC and the Photos
database is read from a staged copy. Previews decode with the
`image` crate or ffmpeg (HEIC stills, video posters); phone videos
play through an ffmpeg decode session (raw frames + PCM).
Pushing uploads files into DCIM under generated names inside a
locked sync session, applies database edits to the staged copy —
keeping a rotated `Photos.sqlite.backup` first — then swaps it
into place. Album create/add/delete uses the same staged database.

**Contacts.** Three-way sync through an editable local workspace:
Thunderbird's per-file SQLite address books are read read-only
(Mailcraft via its vCard/CSV export), merged into the workspace
(UID/phone/email matches merge automatically with duplicates
skipped; scalar conflicts and name-only probable matches wait for
your choice in Manual mode), then pushed to the iPhone over live
MobileSync with persisted sync anchors. Sync-to-Thunderbird writes
the workspace back additively, backup first, and refuses to run
while Thunderbird is open (it locks its address book).

**Safety model.** Everything is additive by default — syncs never
implicitly delete device content. Database work happens on staged
copies with backups, preflight checks fail closed, and any
operation that needs the phone explains itself in plain language
in the wizard before anything is written.

## Installing (Debian package — for testing)

The supported way to try iPhoneMagic is the `.deb` package. It
installs the app, desktop entry and icon, and pulls in everything
needed at install time: `usbmuxd` (whose udev rules auto-start the
service whenever you plug in the phone — nothing to enable by
hand), `ffmpeg`, and the shared libraries the binary links
against. Full instructions: [docs/USAGE.md](docs/USAGE.md).

Download `iphonemagic_0.1.0_amd64.deb` from
[GitHub Releases](https://github.com/darrenedward/iPhoneMagic/releases),
then:

```sh
sudo apt install ./iphonemagic_0.1.0_amd64.deb
```

Then launch the app either way:

- **Desktop menu:** open your application launcher (KDE
  Application Launcher / GNOME Activities), search
  **iPhoneMagic**, and click it — the package installs the menu
  entry and icon, and clicking launches the app directly.
- **Terminal:** run `iphonemagic gui` — identical launch, plus
  live log output in the terminal (handy for bug reports).

Make sure your iPhone is paired/trusted with `usbmuxd` (plug it in,
unlock it, tap Trust) before first launch.

To build the package yourself from this repo:

```sh
sudo apt install debhelper cargo rustc pkg-config libwayland-dev \
  libxkbcommon-dev libasound2-dev libudev-dev libusb-1.0-0-dev \
  libx11-dev libxcb1-dev libxrandr-dev libxi-dev
dpkg-buildpackage -us -uc -b
sudo apt install ../iphonemagic_0.1.0_amd64.deb
```

(The `iphonemagic-dbgsym` package the build also produces is
optional debug symbols for crash reports.)

### Developers: run from source

```sh
git clone https://github.com/darrenedward/iPhoneMagic
cd iPhoneMagic
# System libraries the Rust build links against (wayland-sys, alsa-sys, …).
# Without these, cargo fails with e.g. "Package 'wayland-client' not found".
sudo apt install cargo rustc pkg-config libwayland-dev \
  libxkbcommon-dev libasound2-dev libudev-dev libusb-1.0-0-dev \
  libx11-dev libxcb1-dev libxrandr-dev libxi-dev
cargo build --features gui
./target/debug/iphonemagic gui
```

One honest caveat until security PR1 lands (see Roadmap): the app
stages database copies under `/tmp`; on a single-user machine
that's fine, on a shared machine treat it as known debt.

## Roadmap

- [ ] **iPhone backup — the next feature.** Full device backup from
      your iPhone to your Linux machine (the `ios-core` backup service
      is already a dependency), so a Linux-only workflow doesn't mean
      "my backup lives on a Windows box I don't own anymore".
- [ ] **Security hardening (PR1–PR6)** from the 2026-12-09 audit:
      private staging/state permissions, worker panic supervision,
      hostile-input bounds/timeouts, filename sanitisation, dependency
      hygiene. Summary in [NEXT.md](NEXT.md).
- [x] **Debian package (.deb)** — `debian/` packaging built and
      smoke-tested (`iphonemagic_0.1.0_amd64.deb`, usbmuxd + ffmpeg
      runtime deps). Remaining: install verification on a clean
      system, lintian/hardening-check pass.

## Development

[`NEXT.md`](NEXT.md) summarises where the project is heading and
the current status of the work above.
Run the tests before submitting anything:

```sh
cargo test --features gui
```

## Credits

Sync and device-protocol capabilities are built on open-source Rust
crates by their respective authors:

- **rustunes** — ATC music-sync engine (device writes, journaling,
  verification, offline planning)
- **music-protocol** — MediaLibrary catalogue reading/writing.
  Vendored under `third_party/music-protocol` with a local patch
  tolerating iOS empty-name placeholder albums that share a sync_id
  (see the `LOCAL PATCH` comments; the patches are marked in-tree).
- **ios-core** — usbmuxd/lockdown/AFC device communication
- **idevice** — MobileSync (`com.apple.Contacts`) for live contacts sync
- **lofty** — local audio tag reading; **rodio/symphonia** — playback

These projects do the hard protocol work; iPhoneMagic is the
desktop application around them.

## License

MIT — see [LICENSE](LICENSE). Vendored crates under `third_party/`
retain their own MIT licences (see their `LICENSE` files).
