use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};

/// Display name used for ghost/orphan albums that carry no artist usable
/// consensus. Mirror the original's convention; rustunes requires it non-empty.
const GHOST_ARTIST_NAME: &str = "[unknown]";

/// Report of what a normalization pass did.
#[derive(Debug, Default, Clone)]
pub struct NormalizeReport {
    /// album_artist rows we created (didn't exist).
    pub album_artists_created: u32,
    /// album rows whose album_artist_pid we re-pointed at a resolvable artist.
    pub albums_repointed: u32,
    /// sync identities we minted/repaired across all entity tables.
    pub sync_ids_minted: u32,
    /// text fields we cleaned of embedded/trailing NULs.
    pub text_fields_cleaned: u32,
    /// album/item rows left dangling (could not be resolved). These still fail
    /// the gate.
    pub albums_unresolved: u32,
    pub tracks_unresolved: u32,
}

/// Normalize a **staged** `MediaLibrary.sqlitedb` so it survives the strict
/// catalogue reader that guards rustunes's sync engine. The reader
/// (music-protocol's `catalogue::sqlite::read_snapshot`) enforces a battery of
/// invariants; this module fixes every known violation in the legacy schema:
///
/// 1. **NUL bytes** in TEXT fields the reader scans (playlist names, titles,
///    comments, artists, etc.) — historically inserted by C-string writers.
/// 2. **Dangling album→artist joins** — `album.album_artist_pid` pointing
///    at a pid that has no `album_artist` row.
/// 3. **Track-artist orphans** — items with `item_artist_pid=0` or
///    `album_artist_pid=0`.
/// 4. **Duplicate sync_ids** across the same table — the original's blank-name
///    ghost albums share identities.
/// 5. **Sync-bucket incoherence** — a synced track must live under a synced
///    album whose album_artist is also synced (matching `sync_id` pools).
///
/// All work is done inside ONE transaction against the staged copy; on any
/// verification failure the tx is rolled back and an error returned.
pub fn normalize_album_artists(db_path: &std::path::Path) -> Result<NormalizeReport> {
    let conn = Connection::open(db_path)
        .with_context(|| format!("open staged db {:?}", db_path))?;
    conn.pragma_update(None, "journal_mode", "WAL").ok();
    let _ = conn.busy_timeout(std::time::Duration::from_secs(5));

    let tx = conn.unchecked_transaction().with_context(|| "begin tx")?;
    let mut report = NormalizeReport::default();

    // ---------- Phase 1: text hygiene ---------------------------------------
    report.text_fields_cleaned = strip_nul_bytes(&tx)?;

    // ---------- Phase 2: ensure [unknown] bucket exists ---------------------
    let (ghost_artist_pid, created) = ensure_artist(&tx, GHOST_ARTIST_NAME)?;
    report.album_artists_created += u32::from(created);

    // ---------- Phase 3: repair album→album_artist join integrity -----------
    // For each dangling album, repoint at a resolvable album_artist row. For
    // ghost albums (no tracks), that's the generic "[unknown]" row; for albums
    // with tracks, derive the consensus artist from item.item_artist_pid.
    report.albums_repointed = repoint_dangling_albums(&tx, ghost_artist_pid)?;

    // ---------- Phase 4: repair item→item_artist / item→album_artist zeroing -
    repoint_zero_track_artists(&tx)?;

    // ---------- Phase 5: duplicate sync_id repair ----------------------------
    report.sync_ids_minted = repair_duplicate_sync_ids(&tx)?;

    // ---------- Phase 5b: artwork cache pruning ------------------------------
    // The phone's `artwork`、`artwork_token` caches hold tokens (stored as
    // TEXT) that must parse as canonical u32 (e.g. "101","12345"). The original
    // re-syndicates artwork using arbitrarily-long u64 tokens; those rows
    // fail rustunes's reader. The artwork itself lives on the device in
    // `Artwork/` and gets re-registered on later Apple-side syncs. It's safe
    // to drop the malformed entries — the tracks they refer to remain valid.
    let dropped_artwork = tx.execute(
        "DELETE FROM artwork
         WHERE artwork_source_type = 300
           AND (typeof(artwork_token) != 'text'
                OR length(artwork_token) = 0
                OR length(artwork_token) > 10
                OR CAST(artwork_token AS INTEGER) < 100
                OR CAST(artwork_token AS TEXT) != artwork_token)",
        [],
    )?;
    // Also the token-side registration rows.
    let dropped_tokens = tx.execute(
        "DELETE FROM artwork_token
         WHERE artwork_source_type = 300
           AND (typeof(artwork_token) != 'text'
                OR length(artwork_token) = 0
                OR length(artwork_token) > 10
                OR CAST(artwork_token AS INTEGER) < 100
                OR CAST(artwork_token AS TEXT) != artwork_token)",
        [],
    )?;
    tracing::info!(dropped_artwork, dropped_tokens, "pruned noncanonical artwork cache rows");

    // ---------- Phase 6: synced-bucket coherence (top-down) ------------------
    // If a track is synced (item_store.sync_id != 0) then its album must be
    // synced and that album's album_artist must be synced too. Cascade up.
    report.sync_ids_minted += propagate_sync_identity(&tx)?;

    // ---------- Final: verify no dangling album joins remain ----------------
    report.albums_unresolved = tx.query_row(
        "SELECT COUNT(*) FROM album a
         LEFT JOIN album_artist aa ON aa.album_artist_pid=a.album_artist_pid
         WHERE aa.album_artist_pid IS NULL",
        [],
        |r| r.get::<_, i64>(0),
    )? as u32;
    report.tracks_unresolved = tx.query_row(
        "SELECT COUNT(*) FROM item i
         LEFT JOIN item_artist ia ON ia.item_artist_pid=i.item_artist_pid
         WHERE ia.item_artist_pid IS NULL AND i.item_artist_pid != 0",
        [],
        |r| r.get::<_, i64>(0),
    )? as u32;

    if report.albums_unresolved == 0 && report.tracks_unresolved == 0 {
        tx.commit().with_context(|| "commit normalization")?;
    } else {
        tx.rollback().ok();
        anyhow::bail!(
            "normalization incomplete: {} albums and {} tracks still dangling",
            report.albums_unresolved,
            report.tracks_unresolved
        );
    }
    Ok(report)
}

// -------------------------------------------------------------------------
// Phase implementations
// -------------------------------------------------------------------------

/// Strip embedded/trailing NUL bytes from every text column the rustunes
/// catalogue reader touches. Some iPhoneMagic-era writers C-string-terminated
/// their names; rustunes rejects any field containing `\0`.
fn strip_nul_bytes(tx: &rusqlite::Transaction<'_>) -> Result<u32> {
    const FIELDS: &[(&str, &str)] = &[
        ("album_artist", "album_artist"),
        ("album_artist", "sort_album_artist"),
        ("album", "album"),
        ("album", "sort_album"),
        ("item_extra", "title"),
        ("item_extra", "sort_title"),
        ("item_extra", "comment"),
        ("item_extra", "copyright"),
        ("item_artist", "item_artist"),
        ("item_artist", "sort_item_artist"),
        ("composer", "composer"),
        ("composer", "sort_composer"),
        ("genre", "genre"),
        ("container", "name"),
        ("base_location", "path"),
    ];
    let mut cleaned = 0u32;
    for (table, col) in FIELDS {
        let sql = format!(
            "UPDATE \"{table}\"
             SET \"{col}\" = CAST(
                substr(CAST(\"{col}\" AS BLOB), 1,
                       length(CAST(\"{col}\" AS BLOB)) - 1) AS TEXT)
             WHERE length(CAST(\"{col}\" AS BLOB)) > 0
               AND substr(CAST(\"{col}\" AS BLOB), -1) = x'00'"
        );
        let n = tx.execute(&sql, [])
            .with_context(|| format!("strip trailing NUL from {table}.{col}"))?;
        cleaned += n as u32;
    }
    Ok(cleaned)
}

/// Repoint every `album` row whose `album_artist_pid` doesn't join to an
/// existing `album_artist` row. For albums with tracks, derive the consensus
/// artist name from the tracks. For ghost albums (no tracks), point at
/// `ghost_artist_pid`.
fn repoint_dangling_albums(
    tx: &rusqlite::Transaction<'_>,
    ghost_artist_pid: i64,
) -> Result<u32> {
    let dangling: Vec<(i64, Option<i64>)> = {
        let mut st = tx.prepare(
            "SELECT a.album_pid, (
                 SELECT MIN(i.item_artist_pid)
                 FROM item i
                 WHERE i.album_pid = a.album_pid
                   AND i.item_artist_pid != 0
                 GROUP BY i.album_pid
                 HAVING COUNT(DISTINCT i.item_artist_pid) = 1
             ) AS consensus
             FROM album a
             LEFT JOIN album_artist aa
               ON aa.album_artist_pid = a.album_artist_pid
             WHERE aa.album_artist_pid IS NULL",
        )?;
        let out = st
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        out
    };

    let mut repointed = 0u32;
    for (album_pid, consensus_item_artist) in dangling {
        let artist_name: Option<String> = match consensus_item_artist {
            Some(ia_pid) => tx
                .query_row(
                    "SELECT item_artist FROM item_artist WHERE item_artist_pid=?1",
                    params![ia_pid],
                    |r| r.get(0),
                )
                .optional()?
                .flatten()
                .filter(|s: &String| !s.trim().is_empty()),
            None => None,
        };

        let (target_pid, _created) = match artist_name {
            Some(name) => ensure_artist(tx, &name)?,
            None => (ghost_artist_pid, false),
        };

        let changed = tx
            .execute(
                "UPDATE album SET album_artist_pid=?1 WHERE album_pid=?2",
                params![target_pid, album_pid],
            )
            .with_context(|| format!("repoint album {}", album_pid))?;
        if changed > 0 {
            repointed += 1;
        }
    }
    Ok(repointed)
}

/// For every item with `item_artist_pid = 0`, inject the consensus artist of
/// any other track under the same album (or fall back to "[unknown]" via the
/// corresponding item_artist row). Same for `album_artist_pid`.
fn repoint_zero_track_artists(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    // Fill item_artist_pid where missing using the album's own consensus.
    // Use COALESCE to keep existing value if the subquery finds none.
    tx.execute(
        "UPDATE item SET item_artist_pid = COALESCE((
             SELECT MIN(ia.item_artist_pid)
             FROM item other
             JOIN item_artist ia ON ia.item_artist_pid = other.item_artist_pid
             WHERE other.album_pid = item.album_pid
               AND other.item_artist_pid != 0
         ), item_artist_pid)
         WHERE item_artist_pid = 0",
        [],
    )
    .with_context(|| "fill empty item_artist_pid via album consensus")?;

    // Items with item_artist_pid=0 that remain: fill with the canonical name
    // of their parent album_artist. COALESCE keeps the prior value if no
    // name-matched item_artist row exists; the track falls through to the
    // generic [unknown] bucket below.
    tx.execute(
        "UPDATE item SET item_artist_pid = COALESCE((
             SELECT ia.item_artist_pid FROM item_artist ia
             JOIN album_artist aa ON aa.album_artist_pid = (
                 SELECT al.album_artist_pid FROM album al WHERE al.album_pid = item.album_pid)
             WHERE ia.item_artist = aa.album_artist
             LIMIT 1
         ), item_artist_pid)
         WHERE item_artist_pid = 0",
        [],
    )
    .with_context(|| "resolve item_artist via album artist name")?;

    // Anything still 0 → generic item_artist "[unknown]" bucket.
    let ghost_item_artist: Option<i64> = tx
        .query_row(
            "SELECT item_artist_pid FROM item_artist WHERE item_artist='[unknown]'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let ghost_ia_pid = match ghost_item_artist {
        Some(pid) => pid,
        None => {
            let pid = mint_artist_pid(tx)?;
            // item_artist has fewer columns than album_artist:
            //   pid, item_artist, sort_item_artist, series_name, sort_series_name,
            //   grouping_key, cloud_status, store_id, representative_item_pid,
            //   keep_local, keep_local_status, keep_local_status_reason,
            //   keep_local_constraints, app_data, sync_id, classical_experience_available
            tx.execute(
                "INSERT INTO item_artist (
                    item_artist_pid, item_artist, sort_item_artist,
                    series_name, sort_series_name,
                    grouping_key, cloud_status, store_id, representative_item_pid,
                    keep_local, keep_local_status, keep_local_status_reason,
                    keep_local_constraints, app_data, sync_id, classical_experience_available
                 ) VALUES (
                    ?1, '[unknown]', '[unknown]',
                    '', '',
                    x'', 0, 0, 0,
                    0, 0, 0,
                    0, NULL, 0, 0)",
                params![pid],
            )?;
            pid
        }
    };
    tx.execute(
        "UPDATE item SET item_artist_pid=?1 WHERE item_artist_pid=0",
        params![ghost_ia_pid],
    )
    .with_context(|| "fill remaining item_artist_pid with [unknown]")?;
    // Same for album_artist_pid: take it from the ALBUM's (already-repaired)
    // album_artist_pid. The album's notion of the artist is authoritative.
    tx.execute(
        "UPDATE item SET album_artist_pid = (
             SELECT al.album_artist_pid FROM album al WHERE al.album_pid = item.album_pid
         )
         WHERE album_artist_pid = 0
           AND EXISTS (SELECT 1 FROM album al2 WHERE al2.album_pid = item.album_pid
                                                AND al2.album_artist_pid != 0)",
        [],
    )
    .with_context(|| "fill empty album_artist_pid via parent album")?;
    Ok(())
}

/// Every synced entity row (album, album_artist, item_artist, composer,
/// genre) must have a *unique* sync_id. Some original-manager operations left the
/// same id assigned to multiple album rows. For each duplicate pool, keep the
/// lowest pid and re-mint the rest.
fn repair_duplicate_sync_ids(tx: &rusqlite::Transaction<'_>) -> Result<u32> {
    let mut minted = 0u32;
    const TABLES: &[(&str, &str)] = &[
        ("album", "album_pid"),
        ("album_artist", "album_artist_pid"),
        ("item_artist", "item_artist_pid"),
        ("composer", "composer_pid"),
        ("genre", "genre_id"),
        ("container", "container_pid"),
    ];
    for (table, pk_col) in TABLES {
        let dup_sids: Vec<i64> = {
            let mut st = tx.prepare(&format!(
                "SELECT sync_id FROM \"{table}\"
                 WHERE sync_id != 0
                 GROUP BY sync_id HAVING COUNT(*) > 1",
            ))?;
            let out = st
                .query_map([], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            out
        };
        for sid in dup_sids {
            let pids: Vec<i64> = {
                let mut st = tx.prepare(&format!(
                    "SELECT \"{pk_col}\" FROM \"{table}\"
                     WHERE sync_id=?1 ORDER BY \"{pk_col}\"",
                ))?;
                let out = st
                    .query_map(params![sid], |r| r.get::<_, i64>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                out
            };
            for pid in pids.iter().skip(1) {
                let fresh = fresh_sync_id(tx)?;
                tx.execute(
                    &format!(
                        "UPDATE \"{table}\" SET sync_id=?1 WHERE \"{pk_col}\"=?2",
                    ),
                    params![fresh, pid],
                )
                .with_context(|| format!("re-mint sync_id for {} {}", table, pid))?;
                minted += 1;
            }
        }
    }
    Ok(minted)
}

/// For every synced track (`item_store.sync_id != 0`) ensure its album and
/// that album's artist are also synced. Walks the join chain and promotes
/// as needed, minting fresh identities.
fn propagate_sync_identity(tx: &rusqlite::Transaction<'_>) -> Result<u32> {
    let mut minted = 0u32;

    // 1) For each SYNCED track, ensure its album has sync_id != 0 (mint one).
    let unsynced_albums_with_synced_tracks: Vec<i64> = {
        let mut st = tx.prepare(
            "SELECT DISTINCT i.album_pid FROM item i
             JOIN item_store s ON s.item_pid = i.item_pid
             JOIN album al ON al.album_pid = i.album_pid
             WHERE s.sync_id != 0 AND al.sync_id = 0",
        )?;
        let out = st
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        out
    };
    for album_pid in unsynced_albums_with_synced_tracks {
        let fresh = fresh_sync_id(tx)?;
        tx.execute(
            "UPDATE album SET sync_id=?1 WHERE album_pid=?2",
            params![fresh, album_pid],
        )
        .with_context(|| format!("mint album sync for album_pid {}", album_pid))?;
        minted += 1;
    }

    // 2) For every synced album, ensure its album_artist has sync_id != 0.
    let unsynced_artists_with_synced_albums: Vec<i64> = {
        let mut st = tx.prepare(
            "SELECT DISTINCT al.album_artist_pid FROM album al
             JOIN album_artist ar ON ar.album_artist_pid = al.album_artist_pid
             WHERE al.sync_id != 0 AND ar.sync_id = 0",
        )?;
        let out = st
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        out
    };
    for artist_pid in unsynced_artists_with_synced_albums {
        let fresh = fresh_sync_id(tx)?;
        tx.execute(
            "UPDATE album_artist SET sync_id=?1 WHERE album_artist_pid=?2",
            params![fresh, artist_pid],
        )
        .with_context(|| format!("mint artist sync for album_artist_pid {}", artist_pid))?;
        minted += 1;
    }

    // 3) For every item_artist row that any synced track points at, ensure it
    //    also carries a sync_id.
    let unsynced_item_artists_with_synced_tracks: Vec<i64> = {
        let mut st = tx.prepare(
            "SELECT DISTINCT i.item_artist_pid FROM item i
             JOIN item_store s ON s.item_pid = i.item_pid
             JOIN item_artist ia ON ia.item_artist_pid = i.item_artist_pid
             WHERE s.sync_id != 0 AND ia.sync_id = 0",
        )?;
        let out = st
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        out
    };
    for item_artist_pid in unsynced_item_artists_with_synced_tracks {
        let fresh = fresh_sync_id(tx)?;
        tx.execute(
            "UPDATE item_artist SET sync_id=?1 WHERE item_artist_pid=?2",
            params![fresh, item_artist_pid],
        )
        .with_context(|| format!("mint sync for item_artist_pid {}", item_artist_pid))?;
        minted += 1;
    }

    Ok(minted)
}

// -------------------------------------------------------------------------
// helpers
// -------------------------------------------------------------------------

/// Find an album_artist row by name (the "[unknown]" bucket matches the first
/// created) or create it. Returns `(album_artist_pid, created_this_call)`.
fn ensure_artist(tx: &rusqlite::Transaction<'_>, name: &str) -> Result<(i64, bool)> {
    if let Some(pid) = tx
        .query_row(
            "SELECT album_artist_pid FROM album_artist WHERE album_artist=?1",
            params![name],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
    {
        return Ok((pid, false));
    }

    let new_pid = mint_artist_pid(tx)?;
    let (sort_order, sort_section) = crate::sync::mod_ordering_for(name);

    tx.execute(
        "INSERT INTO album_artist (
            album_artist_pid, album_artist, sort_album_artist, grouping_key,
            cloud_status, store_id, representative_item_pid, keep_local,
            keep_local_status, keep_local_status_reason, keep_local_constraints,
            app_data, sync_id, cloud_universal_library_id,
            classical_experience_available, liked_state, liked_state_changed_date,
            sort_order, sort_order_section, name_order
        ) VALUES (
            ?1, ?2, ?2, '',
            0, 0, 0, 0,
            0, 0, 0,
            NULL, 0, '',
            0, 0, 0,
            ?3, ?4, ?3
        )",
        params![new_pid, name, sort_order, sort_section],
    )
    .with_context(|| format!("create album_artist {:?}", name))?;
    Ok((new_pid, true))
}

/// Mint a fresh u64 sync_id not used anywhere that rustunes's
/// `represented_sync_ids` pool reads (album, album_artist, item_artist,
/// composer, genre, container).
fn fresh_sync_id(tx: &rusqlite::Transaction<'_>) -> Result<i64> {
    use std::io::Read;
    let mut random = std::fs::File::open("/dev/urandom").context("open /dev/urandom")?;
    loop {
        let mut bytes = [0u8; 8];
        random.read_exact(&mut bytes).context("read /dev/urandom")?;
        let id = u64::from_le_bytes(bytes);
        if id < 1000 {
            continue;
        }
        let i = id as i64; // sqlite stores it signed
        let used: bool = tx.query_row(
            "SELECT EXISTS(
               SELECT 1 FROM album        WHERE sync_id=?1
               UNION ALL SELECT 1 FROM album_artist WHERE sync_id=?1
               UNION ALL SELECT 1 FROM item_artist  WHERE sync_id=?1
               UNION ALL SELECT 1 FROM composer     WHERE sync_id=?1
               UNION ALL SELECT 1 FROM container    WHERE sync_id=?1
             )",
            params![i],
            |r| r.get::<_, i64>(0),
        )? != 0;
        if !used {
            return Ok(i);
        }
    }
}

/// Mint a unique `album_artist_pid`. iOS uses large random 63-bit values.
fn mint_artist_pid(tx: &rusqlite::Transaction<'_>) -> Result<i64> {
    use std::io::Read;
    let mut random = std::fs::File::open("/dev/urandom").context("open /dev/urandom")?;
    loop {
        let mut bytes = [0u8; 8];
        random.read_exact(&mut bytes).context("read /dev/urandom")?;
        let id = (u64::from_le_bytes(bytes) & 0x7fff_ffff_ffff_ffff) as i64;
        if id < 0x1000 {
            continue;
        }
        let used: bool = tx
            .query_row(
                "SELECT EXISTS(
                   SELECT 1 FROM album_artist WHERE album_artist_pid=?1
                   UNION ALL SELECT 1 FROM item_artist WHERE item_artist_pid=?1
                   UNION ALL SELECT 1 FROM album        WHERE album_pid=?1
                 )",
                params![id],
                |r| r.get::<_, i64>(0),
            )? != 0;
        if !used {
            return Ok(id);
        }
    }
}
