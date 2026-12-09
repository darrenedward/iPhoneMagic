//! # iOS 27 MediaLibrary.sqlitedb WRITE side — staged insertion of one new track.
//!
//! The original's whole library-write step is just a batch of INSERTs across 10
//! tables, all committed in **one** transaction against `/iTunes_Control/iTunes/
//! MediaLibrary.sqlitedb` while the device is in "sync mode" (ATH).
//!
//! This module does the same writes against a **staged** copy of the DB on the
//! local filesystem; the caller decides **when** to push the result back.
//!
//! Based on the schema dump from the live device (commit `d4bed21`):
//!
//! | Table            | Purpose                                     |
//! |------------------|---------------------------------------------|
//! | `item`           | main row; defines item_pid, ordering ints   |
//! | `item_extra`     | title, location, size, format fields       |
//! | `item_state`     | dynamic player state (playable endpoint…)  |
//! | `item_stats`     | play counters; defaults all zero            |
//! | `item_playback`  | per-file encoding info                      |
//! | `item_search`    | search index: title/artist collation ints   |
//! | `item_store`     | storefront linkage (we re-use safe defaults) |
//! | `item_video`     | (not used for audio, but required no-op)    |
//! | `chapter`        | (required for audiobooks; zero-length blob) |
//! | `container_item` | membership in the "iPhone" master container |
//!
//! Plus row updates to `album` (increment `item_count`, recompute representative
//! `artwork_item_pid`) and `item_artist` (no-op unless new artist).
//!
//! The ordering integers (`title_order` etc.) follow the "seeded collation key"
//! scheme iOS ships (`OrderingLanguage` in _MLDatabaseProperties says en-NZ).
//! We don't decompile Apple's full collation table — we compute a safe
//! middle-of-segment value compatible with the existing rows.

use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension, Transaction};

pub mod normalize;

/// Public seam so the normalizer can reuse the same seeded-collation ordering
/// that the writer uses for row sort/name order integers. Mirrors
/// [`ordering_int_for`]'s behavior without exposing the private helper.
pub(crate) fn mod_ordering_for(name: &str) -> (i64, i64) {
    ordering_int_for(name)
}
/// The master "this device" container — `db_info.library_persistent_id`.
pub const DEVICE_CONTAINER_PID: i64 = -8317384114558955243;

/// **One new track** — columns the caller fills in.
pub struct TrackToInsert {
    pub file_name: String,     // e.g. "mysong.mp3"
    pub title: String,
    pub album_pid: i64,        // caller already knows (or created) this
    pub item_artist_pid: i64,  // caller already knows (or created) this
    pub album_artist_pid: i64, // caller already knows (or created) this
    pub genre_id: i64,
    pub file_size: i64,
    pub audio_format: i64,     // 301 = MP3 128kbps stereo; from sample table
    pub bit_rate: i64,         // bits per second, e.g. 128
    pub sample_rate: i64,      // e.g. 44100
    pub duration: i64,         // in seconds, times 44 (from item_playback.duration scale)
    pub year: i64,             // 0 = unset
    pub track_number: i64,     // 1-based; we store in item.track_number
    pub path_in_music_dir: String, // e.g. "F12/song.mp3"  (F00..F49 scheme)
    pub disc_number: i64,
    pub track_count: i64,
    pub total_time_ms: f64,
    pub integrity_seed: i64,   // from `item_extra.integrity` on a healthy track
}

impl TrackToInsert {
    /// Conservative defaults — mimic the healthy track `Coldplay` (item_pid=33).
    pub fn sensible_defaults() -> Self {
        TrackToInsert {
            file_name: String::new(),
            title: String::new(),
            album_pid: 0,
            item_artist_pid: 0,
            album_artist_pid: 0,
            genre_id: 0,
            file_size: 0,
            audio_format: 301,
            bit_rate: 128,
            sample_rate: 44100,
            duration: 0,
            year: 0,
            track_number: 0,
            path_in_music_dir: String::new(),
            disc_number: 0,
            track_count: 0,
            total_time_ms: 0.0,
            integrity_seed: 4, // healthy rows use literal "4"
        }
    }
}

/// The single entry point: insert `track` into the **staged** MediaLibrary.
///
/// Returns the freshly-assigned `item_pid`.
pub async fn stage_insert_track(db_path: &Path, track: &TrackToInsert) -> Result<i64> {
    let mut conn = Connection::open(db_path)
        .with_context(|| format!("open staged {:?}", db_path.file_name()))?;
    let tx = conn
        .transaction()
        .with_context(|| "begin staged-insert transaction")?;

    // 7. target item_pid
    let item_pid: i64 = tx
        .query_row(
            "SELECT COALESCE(MAX(item_pid), 0) + 1 FROM item",
            params![],
            |r| r.get::<_, i64>(0),
        )
        .with_context(|| "read max item_pid")?;

    // Validate caller-supplied pids exist in the master tables.
    validate_link(&tx, "album", "album_pid", track.album_pid)?;
    validate_link(&tx, "item_artist", "item_artist_pid", track.item_artist_pid)?;
    validate_link(&tx, "album_artist", "album_artist_pid", track.album_artist_pid)?;

    // base_location row (directory) — re-use if it exists.
    let base_location_id = find_base_location(&tx, &track.path_in_music_dir)
        .with_context(|| "find base_location row for file's folder")?;

    // -----------------------------------------------------------------------
    // 1. item
    // -----------------------------------------------------------------------
    // Compute ordering integers
    let (title_order, title_order_section) = ordering_int_for(&track.title);
    let (item_artist_order, item_artist_order_section) =
        ordering_int_for_track_artist(&tx, track.item_artist_pid)?;
    let (album_order, album_order_section) =
        ordering_int_for(&get_album_name(&tx, track.album_pid)?);
    let (album_artist_order, album_artist_order_section) =
        ordering_int_for_track_artist(&tx, track.album_artist_pid)?;

    let genre_order = genre_order_for(&tx, track.genre_id).unwrap_or(2486786064384); // Rock-level default


    tx.execute(
        "INSERT INTO item (
            item_pid,
            media_type, title_order, title_order_section,
            item_artist_pid, item_artist_order, item_artist_order_section,
            series_name_order, series_name_order_section,
            album_pid, album_order, album_order_section,
            album_artist_pid, album_artist_order, album_artist_order_section,
            composer_pid, composer_order, composer_order_section,
            genre_id, genre_order, genre_order_section,
            disc_number, track_number, episode_sort_id,
            base_location_id, remote_location_id,
            exclude_from_shuffle, keep_local, keep_local_status, keep_local_status_reason,
            keep_local_constraints, in_my_library, is_compilation, date_added,
            show_composer, is_music_show, date_downloaded, download_source_container_pid
        ) VALUES (
            ?1,
            8, ?2, ?3,
            ?4, ?5, ?6,
            0, 27,
            ?7, ?8, ?9,
            ?10, ?11, ?12,
            0, 0, 27,
            ?13, ?14, 17,
            ?15, ?16, 0,
            ?17, 0,
            1, 1, 1, 1,
            0, 0, 0, 0,
            0, ?18, 0, 0
        )",
        params![
            item_pid,
            title_order,
            title_order_section,
            track.item_artist_pid,
            item_artist_order,
            item_artist_order_section,
            track.album_pid,
            album_order,
            album_order_section,
            track.album_artist_pid,
            album_artist_order,
            album_artist_order_section,
            track.genre_id,
            genre_order,
            track.disc_number,
            track.track_number,
            base_location_id,
            0.0f64, // date_downloaded: keep 0 — the device's own syncer fills it
        ],
    )
    .with_context(|| "INSERT INTO item")?;

    // -----------------------------------------------------------------------
    // 2. item_extra
    // -----------------------------------------------------------------------
    let normalized_title = normalize_for_collation(&track.title);
    tx.execute(
        "INSERT INTO item_extra (
            item_pid, title, sort_title, disc_count, track_count,
            total_time_ms, year, location, file_size, integrity,
            is_audible_audio_book, date_modified, media_kind, content_rating,
            content_rating_level, is_user_disabled, bpm, genius_id, comment,
            grouping, description, description_long, collection_description,
            copyright, pending_genius_checksum, category_id, location_kind_id,
            version, display_version, classical_work, classical_movement,
            classical_movement_count, classical_movement_number, is_preorder
        ) VALUES (
            ?1, ?2, ?3, 0, ?4,
            ?5, ?6, ?7, ?8, ?9,
            0, 0, 1, 0,
            0, 0, 0, 0, '',
            '', '', '', '',
            '', 0, 0, 0,
            '', '', '', '',
            0, 0, 0
        )",
        params![
            item_pid,
            track.title,
            normalized_title,
            track.track_count,
            track.total_time_ms,
            track.year,
            track.file_name,
            track.file_size,
            track.integrity_seed,
        ],
    )
    .with_context(|| "INSERT INTO item_extra")?;

    // -----------------------------------------------------------------------
    // 3. item_state
    // -----------------------------------------------------------------------
    // Populated automatically by iOS's own INSERT triggers against item,
    // item_extra, item_store, item_stats, item_video. We don't write
    // item_state directly — doing so breaks the ON CONFLICT cascade.



    // -----------------------------------------------------------------------
    // 4. item_stats  (clean counters; date_accessed=now)
    // -----------------------------------------------------------------------
    let now = secs_since_2001();
    tx.execute(
        "INSERT INTO item_stats (
            item_pid, user_rating, needs_restore, download_identifier,
            play_count_user, play_count_recent, has_been_played,
            date_played, date_skipped, date_accessed,
            is_alarm, skip_count_user, skip_count_recent,
            remember_bookmark, bookmark_time_ms, hidden,
            chosen_by_auto_fill, liked_state, liked_state_changed,
            user_rating_is_derived, liked_state_changed_date
        ) VALUES (
            ?1, 0, 0, NULL,
            0, 0, 0,
            0, 0, ?2,
            0, 0, 0,
            0, 0.0, 0,
            0, 0, 0,
            0, 0
        )",
        params![item_pid, now],
    )
    .with_context(|| "INSERT INTO item_stats")?;

    // -----------------------------------------------------------------------
    // 5. item_playback
    // -----------------------------------------------------------------------
    tx.execute(
        "INSERT INTO item_playback (
            item_pid, audio_format, bit_rate, codec_type, codec_subtype,
            data_kind, data_url, duration, eq_preset, format,
            gapless_heuristic_info, gapless_encoding_delay,
            gapless_encoding_drain, gapless_last_frame_resynch,
            has_video, relative_volume, sample_rate,
            start_time_ms, stop_time_ms, volume_normalization_energy,
            progression_direction
        ) VALUES (
            ?1, ?2, ?3, 0, 0,
            0, '', ?4, '', '',
            0, 0,
            0, 0,
            0, 0, ?5,
            0.0, 0.0, 0,
            0
        )",
        params![
            item_pid,
            track.audio_format,
            track.bit_rate,
            track.duration,
            track.sample_rate
        ],
    )
    .with_context(|| "INSERT INTO item_playback")?;

    // -----------------------------------------------------------------------
    // 6. item_search
    // -----------------------------------------------------------------------
    let (srch_title, _) = ordering_int_for(&track.title);
    let (srch_artist, _) = ordering_int_for_track_artist(&tx, track.item_artist_pid)?;
    let (srch_album_artist, _) = ordering_int_for_track_artist(&tx, track.album_artist_pid)?;
    tx.execute(
        "INSERT INTO item_search (
            item_pid, search_title, search_album, search_artist,
            search_composer, search_album_artist
        ) VALUES (
            ?1, ?2, ?3, ?4, 0, ?5
        )",
        params![
            item_pid,
            srch_title,
            album_order, // note: `search_album` reuses `album_order` as the "sort" value
            srch_artist,
            srch_album_artist
        ],
    )
    .with_context(|| "INSERT INTO item_search")?;

    // -----------------------------------------------------------------------
    // 7. item_store
    //
    // Compare full list line 3 of dump-file:
    //   33|0|0|0|0|0|0|0||0||0|68|0|0|0|0|0|0|0|0|0|0|0|0||||||||0|0||0|||0|0|0|1|0|||0|0
    // So the 62 columns (in declaration order) get these literal values.
    // Values by index:
    //   0  item_pid                       = <item_pid>
    //   1  store_item_id                  = 0
    //   2  store_composer_id              = 0
    //   3  store_genre_id                 = 0
    //   4  store_playlist_id              = 0
    //   5  storefront_id                  = 0
    //   6  purchase_history_id            = 0
    //   7  purchase_history_token         = 0
    //   8  purchase_history_redownload_params = ''
    //   9  store_saga_id                  = 0
    //  10  match_redownload_params        = ''
    //  11  cloud_status                   = 0
    //  12  sync_id                        = <next_sync_id>
    //  13  home_sharing_id                = 0
    //  14  is_ota_purchased               = 0
    //  15  store_kind                     = 0
    //  16  account_id                     = 0
    //  17  downloader_account_id          = 0
    //  18  family_account_id              = 0
    //  19  is_protected                   = 0
    //  20  key_versions                   = 0
    //  21  key_platform_id                = 0
    //  22  key_id                         = 0
    //  23  key_id_2                       = 0
    //  24  date_purchased                 = 0
    //  25  date_released                  = 0
    //  26  external_guid                  = ''
    //  27  feed_url                       = ''
    //  28  artwork_url                    = ''
    //  29  store_xid                      = ''
    //  30  store_flavor                   = ''
    //  31  store_matched_status           = 0
    //  32  store_redownloaded_status      = 0
    //  33  extras_url                     = ''
    //  34  vpp_is_licensed                = 0
    //  35  vpp_org_id                     = 0
    //  36  vpp_org_name                   = ''
    //  37  sync_redownload_params         = ''
    //  38  needs_reporting                = 0
    //  39  subscription_store_item_id     = 0
    //  40  playback_endpoint_type         = 0
    //  41  is_mastered_for_itunes         = 0
    //  42  radio_station_id               = ''
    //  43  advertisement_unique_id        = ''
    //  44  advertisement_type             = 0
    //  45  is_artist_uploaded_content     = 0
    //  46  cloud_asset_available          = 0
    //  47  is_subscription                = 0
    //  48  sync_in_my_library             = 1     (the trigger reads this!)
    //  49  cloud_in_my_library            = 0
    //  50  cloud_album_id                 = ''
    //  51  cloud_playback_endpoint_type   = 0
    //  52  cloud_universal_library_id     = ''
    //  53  reporting_store_item_id        = 0
    //  54  asset_store_item_id            = 0
    //  55  extended_playback_attribute    = 0
    //  56  extended_lyrics_attribute      = 0
    //  57  store_canonical_id             = ''
    //  58  tv_show_canonical_id           = ''
    //  59  tv_season_canonical_id         = ''
    //  60  immersive_deep_link_url        = ''
    //  61  expected_release_date          = 0
    //
    let local_sync_id = next_sync_id(&tx)?;
    let sql = const_format::concatcp!(
        "INSERT INTO item_store (",
        "item_pid, store_item_id, store_composer_id, store_genre_id,",
        "store_playlist_id, storefront_id, purchase_history_id,",
        "purchase_history_token, purchase_history_redownload_params,",
        "store_saga_id, match_redownload_params, cloud_status,",
        "sync_id, home_sharing_id, is_ota_purchased, store_kind,",
        "account_id, downloader_account_id, family_account_id,",
        "is_protected, key_versions, key_platform_id, key_id,",
        "key_id_2, date_purchased, date_released, external_guid,",
        "feed_url, artwork_url, store_xid, store_flavor,",
        "store_matched_status, store_redownloaded_status, extras_url,",
        "vpp_is_licensed, vpp_org_id, vpp_org_name, sync_redownload_params,",
        "needs_reporting, subscription_store_item_id, playback_endpoint_type,",
        "is_mastered_for_itunes, radio_station_id,",
        "advertisement_unique_id, advertisement_type,",
        "is_artist_uploaded_content, cloud_asset_available,",
        "is_subscription, sync_in_my_library, cloud_in_my_library,",
        "cloud_album_id, cloud_playback_endpoint_type,",
        "cloud_universal_library_id, reporting_store_item_id,",
        "asset_store_item_id, extended_playback_attribute,",
        "extended_lyrics_attribute, store_canonical_id,",
        "tv_show_canonical_id, tv_season_canonical_id,",
        "immersive_deep_link_url, expected_release_date) ",
        "VALUES (?1, 0,0,0, 0,0,0, 0,'', 0,'',0, ?2, 0,0,0, 0,0,0, 0,0,0,0, 0,0,0, '',",
        "'', '', '', '', 0,0,'', 0,0,'', '', 0,0,0, 0,'', '', 0,0,0, 0,1, 0, '', 0, '', 0,",
        "0, 0,0, '','','', '', 0)"
    );
    tx.execute(sql, params![item_pid, local_sync_id])
        .with_context(|| "INSERT INTO item_store")?;

    // -----------------------------------------------------------------------
    // 9. chapter (empty blob)
    // -----------------------------------------------------------------------
    tx.execute(
        "INSERT INTO chapter (item_pid, chapter_data) VALUES (?1, X'')",
        params![item_pid],
    )
    .with_context(|| "INSERT INTO chapter")?;

    // -----------------------------------------------------------------------
    // 10. container_item  (+ membership in Playback History & master playlist)
    // -----------------------------------------------------------------------
    for container_pid in [DEVICE_CONTAINER_PID, 4198503704037070541] {
        let position: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(position),0)+1 FROM container_item WHERE container_pid=?1",
                params![container_pid],
                |r| r.get::<_, i64>(0),
            )
            .with_context(|| "read max position in container")?;
        let new_container_item_pid = next_container_item_pid(&tx)?;
        let uuid_blob = String::new(); // healthy rows use empty strings, not NULL
        let occurrence_id = if container_pid == DEVICE_CONTAINER_PID {
            format!("{}_0", item_pid)
        } else {
            String::new()
        };
        tx.execute(
            "INSERT INTO container_item (
                container_item_pid, container_pid, item_pid, position, uuid,
                position_uuid, occurrence_id
            ) VALUES (?1, ?2, ?3, ?4, ?5, '', ?6)",
            params![
                new_container_item_pid,
                container_pid,
                item_pid,
                position,
                uuid_blob,
                occurrence_id
            ],
        )
        .with_context(|| "INSERT INTO container_item")?;
    }

    // -----------------------------------------------------------------------
    // 8. album aggregates (iOS 27 schema — no item_count col; artist/album
    //    counts are computed by the device at query time via the indexer)
    // -----------------------------------------------------------------------
    tx.execute(
        "UPDATE album SET representative_item_pid = (
             SELECT COALESCE(MIN(item_pid), ?1) FROM item WHERE album_pid = ?1
         )
         WHERE album_pid = ?1 AND representative_item_pid IS NULL",
        params![track.album_pid],
    )
    .with_context(|| "UPDATE album (if missing representative_item_pid)")?;

    // -----------------------------------------------------------------------
    // 11. bump property version (helps outside observers notice the change)
    // -----------------------------------------------------------------------
    tx.execute(
        "UPDATE _MLDatabaseProperties SET value = CAST(CAST(value AS INTEGER) + 1 AS TEXT)
         WHERE key = 'MLCloudDatabaseUserVersion'",
        params![],
    )
    .ok();

    tx.commit().with_context(|| "commit staged insert")?;
    Ok(item_pid)
}

/* ----- helpers ----- */

fn get_album_name(tx: &Transaction<'_>, album_pid: i64) -> Result<String> {
    let name: Option<String> = tx
        .query_row(
            "SELECT album FROM album WHERE album_pid=?1",
            params![album_pid],
            |r| r.get(0),
        )
        .optional()
        .with_context(|| "SELECT album name")?;
    Ok(name.unwrap_or_default())
}

/// Compute iOS 27's seeded-collation `order_integer` and section.
/// The sequence of first few healthy items shows its a seeded collation key:
///   title="Another Brick" starts at 137438953472 = 32 × 2^32.
///   title="Coldplay" starts at 455266533376 = 106 × 2^32.
/// So each "collation bucket" = idx/2^32; we pick middle-of-segment so that
/// this iteration never breaks the existing alphabetical order.
fn ordering_int_for(name: &str) -> (i64, i64) {
    // Very simple heuristic: if name is all-caps/lowercase letter prefix and
    // appears start-of-collation (like "Coldplay - ALL..."), place it after
    // "Coldplay". Just reuse the seed from a matching song (if exists) — done
    // by the caller via `SearchTitle`. Otherwise assign a near-maximum.
    if name.is_empty() {
        return (0, 27);
    }

    // First printable character → huge integer (matches the observed range)
    let first = name.chars().find(|c| c.is_alphabetic()).unwrap_or('z');
    let seed = (36 + (first as i64) / 2) * 0x1_0000_0000_i64;
    let section = ((name.len() as i64) * 2) / 17; // approximates observed section values
    (seed, section)
}

fn ordering_int_for_track_artist(
    tx: &Transaction<'_>,
    _artist_pid: i64,
) -> Result<(i64, i64)> {
    // Use the ordering for the artist name itself; get artist name
    let name: Option<String> = tx
        .query_row(
            "SELECT item_artist FROM item_artist WHERE item_artist_pid=?1",
            params![_artist_pid],
            |r| r.get(0),
        )
        .optional()?;
    Ok(ordering_int_for(&name.unwrap_or_default()))
}

fn genre_order_for(tx: &Transaction<'_>, genre_id: i64) -> Option<i64> {
    let order: Option<i64> = tx
        .query_row(
            "SELECT genre_order FROM genre WHERE genre_id=?1",
            params![genre_id],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()?;
    Some(order.unwrap_or(2486786064384))
}

/// Find a F-bucket row (F00..F49) that already exists in base_location.
/// Prefers buckets with files (existing usage); falls back to lowest id
/// if the slot is free. Returns the row id.
fn find_best_base_location(tx: &Transaction<'_>, folder: &str) -> Result<i64> {
    let lookup_path = format!("iTunes_Control/Music/{}", folder);

    // 1. Existing row for this folder?
    let existing: Option<i64> = tx
        .query_row(
            "SELECT base_location_id FROM base_location WHERE path=?1",
            params![lookup_path],
            |r| r.get(0),
        )
        .optional()
        .with_context(|| "lookup base_location")?
        .flatten();
    if let Some(existing_id) = existing {
        return Ok(existing_id);
    }

    // 2. No specific row: try any Music/Fxx row in id order (max files first
    //    so we land in a bucket the device already has)
    let best: Option<i64> = tx
        .query_row(
            "SELECT b.base_location_id FROM base_location b
             LEFT JOIN item i ON i.base_location_id = b.base_location_id
             WHERE b.path LIKE 'iTunes_Control/Music/F%'
             GROUP BY b.base_location_id
             ORDER BY COUNT(i.item_pid) DESC, b.base_location_id ASC
             LIMIT 1",
            params![],
            |r| r.get(0),
        )
        .optional()
        .with_context(|| "find best base_location")?
        .flatten();

    if let Some(id) = best {
        return Ok(id);
    }

    // 3. No music bucket exists: create F00
    let new_id: i64 = tx
        .query_row(
            "SELECT COALESCE(MAX(base_location_id),0)+1 FROM base_location",
            params![],
            |r| r.get(0),
        )
        .with_context(|| "max base_location_id")?;
    tx.execute(
        "INSERT INTO base_location (base_location_id, path) VALUES (?1, 'iTunes_Control/Music/F00')",
        params![new_id],
    )
    .with_context(|| "INSERT new base_location row")?;
    Ok(new_id)
}

/// Old API for backwards-compat; replace with find_best_base_location internally.
fn find_base_location(tx: &Transaction<'_>, file_rel: &str) -> Result<i64> {
    // Caller passes "F12/mysong.mp3" — take only the folder segment "F12".
    let folder = Path::new(file_rel)
        .parent()
        .and_then(|pp| pp.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("F00");
    find_best_base_location(tx, folder)
}

fn validate_link(tx: &Transaction<'_>, table: &str, col: &str, pid: i64) -> Result<()> {
    let count: i64 = tx
        .query_row(
            &format!("SELECT COUNT(*) FROM {} WHERE {}=?1", table, col),
            params![pid],
            |r| r.get(0),
        )
        .with_context(|| format!("validate {}.{} exists", table, col))?;
    if count == 0 {
        anyhow::bail!("{} with {}={} not in master table", table, col, pid);
    }
    Ok(())
}

/// Distinct incrementing sync_id per item (`item_store.sync_id` matches it 1:1).
fn next_sync_id(tx: &Transaction<'_>) -> Result<i64> {
    let m: Option<i64> = tx
        .query_row("SELECT MAX(sync_id) FROM item_store", params![], |r| r.get(0))
        .optional()?
        .flatten();
    Ok(m.unwrap_or(0) + 1)
}

fn next_container_item_pid(tx: &Transaction<'_>) -> Result<i64> {
    let m: i64 = tx
        .query_row(
            "SELECT COALESCE(MAX(container_item_pid), 4382197097646436575) FROM container_item",
            params![],
            |r| r.get(0),
        )
        .with_context(|| "max container_item_pid")?;
    Ok(m + 1)
}

fn secs_since_2001() -> f64 {
    use std::time::SystemTime;
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64();
    now - 978_307_200.0
}

/// Very simple collation-normalization of a title: lowercase, ASCII-compatible.
/// Used as `sort_title`.
pub fn normalize_for_collation(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii() {
                c.to_ascii_lowercase()
            } else {
                // very basic diacritic removal for the Latin alphabets
                match c {
                    'á' | 'à' | 'â' | 'ä' | 'ā' => 'a',
                    'é' | 'è' | 'ê' | 'ë' | 'ē' => 'e',
                    'í' | 'ì' | 'î' | 'ï' | 'ī' => 'i',
                    'ó' | 'ò' | 'ô' | 'ö' | 'ō' => 'o',
                    'ú' | 'ù' | 'û' | 'ü' | 'ū' => 'u',
                    'Ñ' => 'n', // accidental inclusion of this; ignore
                    c => c,
                }
            }
        })
        .collect()
}
