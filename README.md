<p align="center">
  <img src="branding/wordmark.svg" alt="iPhoneMagic" width="420">
</p>

<p align="center">
  A local-first Debian/Linux manager for music, photos, and contacts on a modern iPhone.
</p>

<p align="center">
  <a href="https://github.com/darrenedward/iPhoneMagic/issues">Issues</a> ·
  <a href="https://github.com/darrenedward/iPhoneMagic/discussions">Discussions</a> ·
  <a href="CONTRIBUTING.md">Contributing</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="branding/README.md">Brand pack</a>
</p>

# iPhoneMagic

iPhoneMagic is an open-source project for people who want to manage an iPhone
from Linux without putting their personal media or contacts into a cloud
service. It is Debian-first, local-first, and intentionally being released
publicly while it is still evolving so other Linux users can test it, report
problems, and help improve the implementation.

The current implementation is tested on Debian with an iPhone 12 Pro running
iOS 26.3.1. Other iPhone models, iOS versions, and distributions need
contributor testing. iPhoneMagic is not affiliated with Apple.

## Project status

This is an active pre-1.0 project. The core workflows are usable, but device
sync code is sensitive to iOS versions and should be tested carefully. Always
keep a separate backup of important phone data while experimenting.

Download the latest Debian package from [Releases](https://github.com/darrenedward/iPhoneMagic/releases)
and share reproducible results in [Issues](https://github.com/darrenedward/iPhoneMagic/issues)
or design and support ideas in [Discussions](https://github.com/darrenedward/iPhoneMagic/discussions).

| Area | Current state |
|---|---|
| Music | Phone/local libraries, sorting, playback, artwork checks, playlists, upload, export, and removal |
| Photos | Phone/local lists, optional thumbnails, camera-roll transfer, local folder sync, and phone albums |
| Contacts | Live MobileSync read/write, Thunderbird-aware local workspace, import/export, review-first comparison, and explicit duplicate/deletion handling |
| Full device backup and restore | Next major milestone |

The next item on the roadmap is a proper user-facing full device backup and
restore workflow: destination selection, progress, resumability, validation,
clear storage requirements, and recovery guidance. The existing contact backup
command is a separate contact/export mechanism; it is not yet the complete
backup product we want iPhoneMagic to provide.

## Why this project exists

- Keep media and contact management local to the Linux computer.
- Make every potentially destructive operation explicit and reviewable.
- Prefer clear progress, verification, and recovery messages over silent work.
- Build a maintainable Rust engine that contributors can extend to other Linux
  distributions.
- Understand and document the device protocols instead of depending on a
  proprietary Windows-only manager.

## What is included

| Path | Purpose |
|---|---|
| [`iphonemagic/`](iphonemagic/) | Rust CLI and device engine for music, photos, contacts, playlists, exports, and database work |
| [`gui/`](gui/) | Tauri desktop application with Music, Photos, Contacts, and Settings views |
| [`branding/`](branding/) | App mark, wordmarks, GitHub avatar, social preview, and icon candidates |

## Install the desktop app

Build the Debian package from source, then install the generated package:

Download the latest Debian package from the
[GitHub Releases page](https://github.com/darrenedward/iPhoneMagic/releases/latest),
then install it with:

```sh
sudo apt install ./iPhoneMagic_0.1.1_amd64.deb
```

Runtime dependencies on Debian/Ubuntu/Kali include:

The generated `.deb` declares the required runtime packages, including
`usbmuxd`, so installing it with `apt` installs them automatically. An internet
connection or configured Debian package mirror is required for dependencies that
are not already installed.

Keep the iPhone unlocked, trusted, and connected by USB while performing device
operations.

The package installs an Applications-menu launcher and the branded icon. When
the package manager identifies the logged-in desktop user, it also creates a
matching shortcut on that user's Desktop. Desktop environments that hide
desktop icons will still show iPhoneMagic in the Applications menu.

The app also has an optional **Open iPhoneMagic when an iPhone connects**
setting. It is disabled by default. When enabled, iPhoneMagic creates a
per-user desktop-session monitor; disabling the setting removes that monitor.
No USB listener or background launcher is installed unless the user opts in.

## Troubleshooting installation

If `apt` reports that a dependency cannot be found, refresh the package index
and retry:

```sh
sudo apt update
sudo apt install ./iPhoneMagic_0.1.1_amd64.deb
```

If the application opens but cannot see the iPhone, check that `usbmuxd` is
installed and running:

```sh
systemctl status usbmuxd
sudo systemctl enable --now usbmuxd
```

Some Debian-family systems restrict USB device access to the `plugdev` group.
If required, add the current user and then log out and back in:

```sh
sudo usermod -aG plugdev "$USER"
```

## Build from source

Install the build dependencies:

```sh
sudo apt install libwebkit2gtk-4.1-dev libssl-dev libcurl4-openssl-dev \
  libayatana-appindicator3-dev librsvg2-dev libxdo-dev \
  cargo nodejs npm
```

Build the engine and desktop package:

```sh
cargo build --manifest-path iphonemagic/Cargo.toml --release
cd gui
npm install
npx tauri build
```

Run the desktop app during development:

```sh
cd gui
npm run tauri dev
```

## Use the CLI directly

```sh
iphonemagic pair
iphonemagic list
iphonemagic add --playlist Mix ~/Music/some-folder
iphonemagic remove "some title" --yes
iphonemagic export --out ~/from-phone
iphonemagic photos --list
iphonemagic photos --out ~/Pictures/iphone
iphonemagic photos --albums
iphonemagic photos --album-create "Trips"
iphonemagic photos --album-add 920 --file /DCIM/100APPLE/IMG_0001.JPG
iphonemagic contacts --out ~/ContactsBackup
iphonemagic local --artwork ~/Music
iphonemagic artwork --apply ~/Music
```

The GUI audits the selected music folder automatically. It does not replace
existing embedded artwork; **Find missing artwork** looks up confident matches
and embeds the downloaded cover into the local MP3/M4A before syncing.

The normal GUI Phone and Sync contact views use live MobileSync Contacts data.
The explicit `contacts` CLI command is the separate full-backup and export path,
producing local JSON plus vCard, CSV, LDIF, and Outlook-style CSV files. The GUI
detects Thunderbird profiles through portable XDG paths and imports
`abook.sqlite` read-only. Mailcraft is detected when present; use its vCard or
Outlook CSV export rather than modifying its private mailbox file.

See [`CONTACTS_TODO.md`](CONTACTS_TODO.md) for the remaining contact-provider
and sync work.

## Contributing

Contributions are welcome. The most useful early contributions are reproducible
device reports, support for additional Debian-family distributions, safer
backup/restore work, iOS-version compatibility fixes, test fixtures, and UI
improvements that make progress and conflicts easier to understand.

Please read [`CONTRIBUTING.md`](CONTRIBUTING.md) before opening a pull request.
Do not include phone databases, media files, contact exports, device IDs,
private logs, build output, or credentials in issues or commits.

## Privacy and safety

iPhoneMagic is designed to be local-first and does not require a cloud account.
It writes to the connected device only when the user starts an explicit
operation. Contact merging and phone-side deletion are review-oriented rather
than silent. Nevertheless, this is device-management software: test with
non-critical data and maintain an independent backup.

## Branding

The reusable logo, wordmarks, app mark, GitHub avatar, and 1280 × 640 social
preview are in [`branding/`](branding/); see the [brand pack guide](branding/README.md)
for palette, variants, and clear-space guidance.

## License

Copyright 2026 iPhoneMagic contributors.

iPhoneMagic is licensed under the [Apache License, Version 2.0](LICENSE).
Contributions intentionally submitted for inclusion in the project are made
available under the same license unless explicitly stated otherwise.
