# Contacts roadmap

This is the Debian-first implementation plan. The code should use portable Linux/XDG conventions so Ubuntu, Mint, Fedora, Arch, and future contributors can add provider adapters without changing the contact manager.

## Completed

- [x] Local contact workspace with editable iPhone fields.
- [x] Search, new contact, field editing, and local JSON persistence.
- [x] vCard, generic CSV, Outlook/Mailcraft-style CSV, LDIF, and JSON export.
- [x] vCard and CSV import.

## Current implementation slice

- [x] Detect installed address-book providers using XDG application/data locations.
- [x] Detect Thunderbird profiles and read `abook.sqlite` without modifying Thunderbird.
- [x] Detect Mailcraft data and provide a safe import/export fallback when no stable native contact API is available.
- [x] Let the user select and remember an active desktop address-book provider.
- [x] Add Phone, Local, and Sync contact views.
- [x] Read the Phone view through live MobileSync (`com.apple.Contacts`) rather than a full backup.
- [x] Detect an iCloud Contacts source and explain why USB sync returns no records.
- [x] Provide an explicit iCloud vCard import path without mixing it with device backup.
- [x] Compare local and phone contacts by stable contact keys, with duplicate and conflict review.
- [x] Detect same-source duplicate groups using exact identifiers and fuzzy name evidence.
- [x] Block sync when duplicate groups need review and offer high-confidence Local merges.
- [x] Import the selected desktop address book into the local workspace without overwriting it.
- [x] Provide a review-first two-way merge for phone-only contacts and Local additions/updates.

## Follow-up before release

- [ ] Add explicit merge choices for field-level conflicts.
- [ ] Add explicit keep-separate decisions for possible same-name matches.
- [x] Add safe, separately confirmed iPhone-side duplicate deletion support.
- [ ] Add provider-specific export destinations and a dry-run preview.
- [x] Add persisted per-device MobileSync anchors and rollback verification for contact write-back.
- [x] Add an explicit, separately confirmed phone-side deletion path; normal two-way sync must never delete phone contacts silently.
- [ ] Add fixture-based tests for Thunderbird profiles, Mailcraft exports, vCard, CSV, LDIF, duplicate detection, and conflict resolution.
- [ ] Document provider support, privacy boundaries, and how contributors add an adapter.
