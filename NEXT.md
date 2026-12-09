# iPhoneMagic status & next milestones

## What's proven (committed 0f207cb / 99167c6 / earlier)

1. **Read-only device access** via ios-core (pairing, lockdownd, AFC):
   `devices`, `ls`, `pull`, `push`, `songs`, `cdb-info`, `gui` shell.
2. **Stage-only sqlite writer** (Phase 4, `src/sync/mod.rs`): inserts a new
   track into iOS 27's MediaLibrary schema, hits all 10 required tables, plus
   iOS triggers auto-fill `item_state`. Round-trip readback validated.
3. **Library normalization** (Phase 5, `src/sync/normalize.rs`): cleans a
   a corrupted staged DB until **rustunes's strict
   catalogue reader accepts it** (the `read_snapshot` GATE now PASSES).

## Next feature: iPhone backup

After the Phase 10 security minimum (PR1 at least), the next feature
is **full iPhone backup to Linux** via the ios-core backup service
(internal spec Phase 12): backup/restore without iTunes, so a Linux-only
workflow never depends on a Windows/Mac box for backups.

## Security audit & Debian packaging (2026-12-09)

Full audit + fix checklist is kept in the project's internal spec
docs (not published); headlines and the PR1–PR6 plan are below.
Headlines from the four completed audits (paths/SQL/permissions,
panic robustness, secrets/subprocess/network, incomplete code):

- **Clean:** no SQL injection (all values bound, identifiers quoted),
  no archive extraction, no hardcoded secrets, no shell anywhere,
  parsers (JPEG/PNG/TIFF, vCard, plist, rusqlite) guarded; only 20
  production `unwrap()`s; no `unsafe` in `src/`; vendored crate patches
  diffed minimal (5 files, all marked `LOCAL PATCH`).
- **Incomplete-code audit (PR7):** user-visible dead ends — Files
  "Push" button can never work (target path is a fixed nonexistent
  string), Mailcraft/Local/Custom contacts sources are dead ends
  (bare `.vcf` import never wired), the music engine uses a separate
  UDID from the rail's device field (wrong-phone risk with two
  phones), CLI `import-media` orphan files + `cdb-info` always
  fails, contacts workspace can be silently wiped after a load
  failure, corrupt `settings.json` silently resets. Dead code:
  unused `control`/`device`/`error` modules, empty `full` feature.
- **Playlist push via ATC (todo):** local playlists currently upload
  by staged database swap under the iTunes sync lock (`syncDidFinish`
  is posted, but mediaplayerd doesn't re-read a swapped DB file —
  force-quit/reopen Music on the phone to refresh; songs synced by
  the engine don't have this problem). Proper fix: commit playlists
  through the ATC engine (`prepare_playlists` mutation) like songs.
- **Upstream watch:** lockdownd TLS verification is disabled in both
  `ios-core` and `idevice` (acceptable over USB; do not enable rustunes
  Wi-Fi mode until fixed upstream). Dependency hygiene: drop unused
  `rustls 0.21`/`ring`, align `image` 0.24→0.25 (PR6).
- **Fix before packaging (PR1):** predictable `/tmp` staging roots
  (`/tmp/iphonemagic-catalog`, `/tmp/iphonemagic-library`) written with
  default permissions and never cleaned up; state files (contacts
  workspace, DB backups) created 0644 — verified on this machine:
  the pre-rename config dir is 0775 under umask 002. Move staging to
  XDG state/`XDG_RUNTIME_DIR`, create 0700/0600, tighten existing dirs.
- **Fix before public release (PR2/PR3):** worker thread has no panic
  supervision (a panic hangs the GUI silently); MobileSync frame lengths
  and `ffmpeg`/`ffprobe` subprocesses are unbounded (no caps/timeouts);
  iTunesCDB parser trusts length fields (CLI-only today).
- **Packaging next:** `debian/` skeleton (control with usbmuxd+ffmpeg
  runtime deps, rules, changelog, desktop entry, man page), `cargo vendor`
  offline-build decision, then build the `.deb` and run `lintian` +
  `hardening-check` (not yet installed on the dev machine).
  `debian/copyright` must credit vendored `third_party/music-protocol`
  and `third_party/rustunes` (both MIT, © Feim Biba).

## What rustunes gives us

`music-protocol` crate (MIT, on crates.io) is a complete, tested re-
implementation of Apple's `com.apple.atc` (the modern ATH):

- TLS service connect, message framing, Grappa session handshake
- Catalogue reader (`read_snapshot`) — strict, audit-grade
- Mutation planner + insertion verification (SQL batching / ATC commit)
- Transfer pipeline (AFC + checksums + artwork)
- CLI `rustunes sync|push|catalog|metadata` shows the workflow

## The normalize-then-sync pipeline (the clean-room parity path)

```
local source files
     │
     ▼
  music-protocol / rustunes sync engine
     │  uses idevice crate transport (lockdownd + AFC + ATC TLS)
     │  + reads /var/lib/lockdown pair records (same as ios-core)
     │  + talks to com.apple.atc on the phone
     ▼
  phone commits the new track row against svc daemon
     │  the daemon rewrites MediaLibrary.sqlitedb AND iTunesCDB for us
     ▼
  validate via catalog readback (rustunes's catalogue query)
  AND via our own stage_insert_track-tested queries (sanity)
```

## Specifically: how to integrate

Parity scope (import = add tracks; export = pull to local fs) requires:

### Phase 6 - in-iPhoneMagic (small)
- Wrap music-protocol's `Session` + `Mutation` calls in our own `src/musicmod`
  alongside the existing raw AFC push.
- Transport swap: keep ios-core for `devices/ls/pull/push`, add a **private**
  `idevice`-backed channel for the ATC session. The code can share the
  usb-powered pairing-trust so there's only ever one pairing record.
- GUI: import-media button calls music-protocol's plan-and-apply flow with
  the catalog loaded from `read_snapshot`, then does the real commit.

### Phase 7 - device workflow (one-shot)
1. On connect, pull `MediaLibrary.sqlitedb` and `iTunesCDB` into
   `.local/state/iphonemagic/staged/` (existing `pull` path).
2. Run `normalize::normalize_album_artists` on the staged copies. Commit the
   normalized master with a fresh WAL checkpoint.
3. Push the normalized DB back to the device (via AFC, atomic swap w/
   `CTM_Backup`-style backup first). Music.app needs a restart; display prompt.
4. Call rustunes's `sync` json-based IPC (or lower-level) from our process.

The `replace-library` mode in rustunes is exactly the pattern but too abrupt;
we can do it piecewise (per file) via `plan`-engine calls.

### Phase 8 - polish/UI
- GUI: library browser; sortable; checkboxes; "import..." pick; progress.
- Export: AFC `pull` back of F-bucket media + ID3 recovery from item_extra.
- Playlist side (later).

## Vision consolidation

- **iPhoneMagic** (this repo) — the music/photo/contacts manager (clean-room rebuild).
- The earlier separate Tauri-based iPhoneMagic project is retired
  (moved aside locally and renamed `iPhoneMagic_old` on GitHub);
  this repo supersedes it — its contacts design remains a reference
  in the internal spec docs.

## What we learned the hard way today

- iTunesCDB is *still* authoritative on iOS 27; track not in CDB = invisible
  in Music.app. The retired app's broken track proved this by being absent from
  the CDB dump. Reading the CDB was the diagnostic that revealed it.
- The original Windows manager itself writes the sqlite; iTunesCDB is generated on-commit by the
  phone's MediaLibrary-atc daemon *when* the ATH handshake allows it. Doing
  raw sqlite writes without ATH is accepted only on the spare WAL sectors.
- The library has dozens of instance of a sentinel row `[unknown]` that both
  The original writer *and* rustunes treat in distinct ways; reconciling it is
  the most frequent normalization need.
- Album identities are seeded-hash keys (e.g. "Rin" → 0x24000000000 +
  0x0000_0000_0096D1B000 etc.). The Writer's `ordering_int_for` recovers
  the seeding formula from rows in the DB; not a fixed rule.
