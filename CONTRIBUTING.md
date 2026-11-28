# Contributing to iPhoneMagic

Thank you for helping make iPhone management on Linux better. iPhoneMagic is
Debian-first today, but the code is intended to be useful to Ubuntu, Mint,
Fedora, Arch, and other Linux contributors too.

## Before opening an issue

- Check existing [issues](https://github.com/darrenedward/iPhoneMagic/issues).
- Include the Linux distribution, desktop environment, iPhone model, iOS
  version, and the exact operation that failed.
- Redact device identifiers, contact details, media names, private paths, and
  logs that contain personal data.
- Say whether the problem affects the CLI, the Tauri GUI, or both.

Screenshots and short, sanitized command output are especially useful for UI
and device-protocol problems.

## Development setup

Install the Debian build dependencies from the README, then run:

```sh
cargo test --manifest-path iphonemagic/Cargo.toml --all-targets
cargo test --manifest-path gui/src-tauri/Cargo.toml --lib
node --check gui/ui/app.js
node --check gui/ui/music.js
node --check gui/ui/photos.js
node --check gui/ui/contacts.js
```

Run the GUI with:

```sh
cd gui
npm install
npm run tauri dev
```

Keep a real iPhone test separate from unit tests. Device operations can write
databases and media, so use a test device or data set whenever possible.

## Pull requests

- Keep changes focused and explain the user-visible behavior.
- Add or update a regression test when a bug has a deterministic seam.
- Preserve the local-first and review-before-destructive-action principles.
- Keep transport, database, and UI changes separated when practical.
- Update the README or design notes when behavior or safety boundaries change.
- Do not commit phone backups, SQLite databases, media, generated bundles,
  credentials, device IDs, or private logs.

Describe what you tested and what you could not test. A pull request that
requires a specific iPhone model or iOS version should say so clearly.

## Good first contributions

- Add fixtures for Thunderbird, vCard, CSV, or Mailcraft exports.
- Improve iOS-version/schema detection.
- Extend the backup/restore progress and verification workflow.
- Test Ubuntu, Mint, Fedora, or Arch packaging.
- Improve accessible states, error explanations, and keyboard navigation.
