//! Reconcile a local add selection with the tracks already on the phone.
//!
//! The planner has no device or database side effects.  It gives the add
//! command one deterministic decision: upload new identities, link existing
//! identities to the requested playlist, and ignore identities that are
//! already linked there.

use crate::sync::track_key;
use std::collections::{HashMap, HashSet};

/// The identity fields used by the sync and add workflows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub artist: String,
    pub title: String,
}

/// A phone track reduced to the fields needed for reconciliation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingTrack {
    pub item_pid: i64,
    pub artist: String,
    pub title: String,
    pub in_target_playlist: bool,
}

/// The side-effect-free result consumed by the add command.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Zero-based indexes in the local selection that need to be uploaded.
    pub upload_indexes: Vec<usize>,
    /// Existing phone tracks that need a new membership in the target
    /// playlist.  PIDs are unique even when the local selection contains the
    /// same identity more than once.
    pub existing_pids_to_link: Vec<i64>,
    /// Number of selected files whose identity is already in the target
    /// playlist.
    pub already_in_playlist: usize,
    /// Number of selected files already on the phone when no playlist was
    /// requested.  These are intentionally not uploaded again.
    pub already_on_phone: usize,
    /// Number of repeated identities within the local selection after the
    /// first occurrence.  Only the first occurrence is uploaded.
    pub duplicate_selection: usize,
}

/// Build the add plan for a local selection.
pub fn build(
    candidates: &[Candidate],
    existing_tracks: &[ExistingTrack],
    playlist_selected: bool,
) -> Plan {
    let mut phone_by_key = HashMap::new();
    for track in existing_tracks {
        // The library should normally contain one row per identity.  If an
        // older library has duplicates, prefer the row already in the target
        // playlist.  This avoids adding a second duplicate row to that
        // playlist while the user is repairing an older library.
        let entry = phone_by_key.entry(track_key(&track.artist, &track.title));
        match entry {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(track);
            }
            std::collections::hash_map::Entry::Occupied(mut entry)
                if !entry.get().in_target_playlist && track.in_target_playlist =>
            {
                entry.insert(track);
            }
            std::collections::hash_map::Entry::Occupied(_) => {}
        }
    }

    let mut plan = Plan::default();
    let mut seen_selection = HashSet::new();
    let mut linked = HashSet::new();

    for (index, candidate) in candidates.iter().enumerate() {
        let key = track_key(&candidate.artist, &candidate.title);
        if let Some(existing) = phone_by_key.get(&key) {
            if playlist_selected {
                if existing.in_target_playlist {
                    plan.already_in_playlist += 1;
                } else if linked.insert(existing.item_pid) {
                    plan.existing_pids_to_link.push(existing.item_pid);
                }
            } else {
                plan.already_on_phone += 1;
            }
            continue;
        }

        if seen_selection.insert(key) {
            plan.upload_indexes.push(index);
        } else {
            plan.duplicate_selection += 1;
        }
    }

    plan
}

#[cfg(test)]
mod tests {
    use super::{build, Candidate, ExistingTrack};

    fn candidate(artist: &str, title: &str) -> Candidate {
        Candidate {
            artist: artist.into(),
            title: title.into(),
        }
    }

    fn existing(pid: i64, artist: &str, title: &str, in_target_playlist: bool) -> ExistingTrack {
        ExistingTrack {
            item_pid: pid,
            artist: artist.into(),
            title: title.into(),
            in_target_playlist,
        }
    }

    #[test]
    fn links_existing_tracks_and_uploads_only_the_new_selection() {
        let candidates = (0..10)
            .map(|index| candidate("Artist", &format!("Song {index}")))
            .collect::<Vec<_>>();
        let existing_tracks = (0..7)
            .map(|index| existing(index + 1, "Artist", &format!("Song {index}"), false))
            .collect::<Vec<_>>();

        let plan = build(&candidates, &existing_tracks, true);

        assert_eq!(plan.upload_indexes, vec![7, 8, 9]);
        assert_eq!(plan.existing_pids_to_link, (1..=7).collect::<Vec<_>>());
        assert_eq!(plan.already_in_playlist, 0);
        assert_eq!(plan.already_on_phone, 0);
    }

    #[test]
    fn does_not_relink_tracks_already_in_the_target_playlist() {
        let candidates = vec![candidate("Artist", "Song")];
        let existing_tracks = vec![existing(42, "artist", "song", true)];

        let plan = build(&candidates, &existing_tracks, true);

        assert!(plan.upload_indexes.is_empty());
        assert!(plan.existing_pids_to_link.is_empty());
        assert_eq!(plan.already_in_playlist, 1);
    }

    #[test]
    fn skips_existing_tracks_without_a_playlist() {
        let candidates = vec![candidate("Artist", "Song")];
        let existing_tracks = vec![existing(42, "Artist", "Song", false)];

        let plan = build(&candidates, &existing_tracks, false);

        assert!(plan.upload_indexes.is_empty());
        assert_eq!(plan.already_on_phone, 1);
    }

    #[test]
    fn uploads_one_copy_when_the_selection_repeats_an_identity() {
        let candidates = vec![
            candidate("Artist", "Song"),
            candidate("artist", "song"),
            candidate("Other", "Song"),
        ];

        let plan = build(&candidates, &[], true);

        assert_eq!(plan.upload_indexes, vec![0, 2]);
        assert_eq!(plan.duplicate_selection, 1);
    }

    #[test]
    fn prefers_an_existing_duplicate_that_is_already_in_the_playlist() {
        let candidates = vec![candidate("Artist", "Song")];
        let existing_tracks = vec![
            existing(10, "Artist", "Song", false),
            existing(11, "Artist", "Song", true),
        ];

        let plan = build(&candidates, &existing_tracks, true);

        assert!(plan.existing_pids_to_link.is_empty());
        assert_eq!(plan.already_in_playlist, 1);
    }
}
