//! Local artwork auditing and conservative online artwork repair.
//!
//! The audit is intentionally local and fast. Repair uses MusicBrainz search
//! plus the Cover Art Archive, and only changes files after a confident match
//! has been found. Existing embedded artwork is never replaced.

use crate::tags::{self, Artwork, Tags};
use anyhow::{Context, Result};
use reqwest::header::CONTENT_TYPE;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const MUSICBRAINZ_URL: &str = "https://musicbrainz.org/ws/2";
const COVER_ART_URL: &str = "https://coverartarchive.org/release-group";
const USER_AGENT: &str = "iPhoneMagic/0.1 (local artwork repair)";
const MIN_SCORE: u64 = 90;
const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AuditSummary {
    pub files: usize,
    pub with_artwork: usize,
    pub missing_artwork: usize,
}

pub fn audit(dir: &Path) -> Result<(Vec<(PathBuf, Tags)>, AuditSummary)> {
    anyhow::ensure!(dir.is_dir(), "music folder {} not found", dir.display());
    let paths = crate::collect_audio(&[dir.to_path_buf()])?;
    let tags = tags::read_all(&paths);
    let mut summary = AuditSummary {
        files: paths.len(),
        ..AuditSummary::default()
    };
    for tag in &tags {
        if tag.artwork.as_ref().is_some_and(|a| !a.data.is_empty()) {
            summary.with_artwork += 1;
        } else {
            summary.missing_artwork += 1;
        }
    }
    Ok((paths.into_iter().zip(tags).collect(), summary))
}

pub async fn repair(dir: &Path) -> Result<()> {
    let (files, audit) = audit(dir)?;
    println!(
        "artwork repair — {} file(s), {} already have artwork, {} missing",
        audit.files, audit.with_artwork, audit.missing_artwork
    );
    if audit.missing_artwork == 0 {
        println!("nothing to repair");
        return Ok(());
    }

    let pending: Vec<_> = files
        .into_iter()
        .filter(|(_, tag)| tag.artwork.as_ref().is_none_or(|a| a.data.is_empty()))
        .collect();
    let total = pending.len();
    for (path, _) in &pending {
        let display_name = path.strip_prefix(dir).unwrap_or(path).display().to_string();
        emit_progress(0, total, "queued", &display_name);
    }
    let client = reqwest::Client::builder().user_agent(USER_AGENT).build()?;
    let mut resolver = Resolver::new(client);
    let mut repaired = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;

    for (index, (path, tag)) in pending.into_iter().enumerate() {
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();
        let display_name = path
            .strip_prefix(dir)
            .unwrap_or(&path)
            .display()
            .to_string();
        emit_progress(index, total, "searching", &display_name);
        match resolver.resolve(&tag).await {
            Ok(Some(candidate)) => match resolver.download(&candidate.image_url).await {
                Ok(image) => match embed(&path, &image) {
                    Ok(()) => {
                        repaired += 1;
                        emit_progress(index + 1, total, "repaired", &display_name);
                        println!("repaired\t{}\t{}", name, candidate.label);
                    }
                    Err(err) => {
                        failed += 1;
                        emit_progress(index + 1, total, "failed", &display_name);
                        eprintln!("failed\t{}\t{err}", path.display());
                    }
                },
                Err(err) if candidate.image_url.starts_with(COVER_ART_URL) => {
                    // Cover Art Archive can have metadata without a usable
                    // image. Try the catalog fallback before reporting a
                    // failure, still using the same high-confidence track
                    // match.
                    match resolver.search_itunes(&tag).await {
                        Ok(Some(fallback)) => match resolver.download(&fallback.image_url).await {
                            Ok(image) => match embed(&path, &image) {
                                Ok(()) => {
                                    repaired += 1;
                                    emit_progress(index + 1, total, "repaired", &display_name);
                                    println!("repaired\t{}\t{}", name, fallback.label);
                                }
                                Err(embed_err) => {
                                    failed += 1;
                                    emit_progress(index + 1, total, "failed", &display_name);
                                    eprintln!("failed\t{}\t{embed_err}", path.display());
                                }
                            },
                            Err(download_err) => {
                                failed += 1;
                                emit_progress(index + 1, total, "failed", &display_name);
                                eprintln!("failed\t{}\tdownload: {download_err}", path.display());
                            }
                        },
                        _ => {
                            failed += 1;
                            emit_progress(index + 1, total, "failed", &display_name);
                            eprintln!("failed\t{}\tdownload: {err}", path.display());
                        }
                    }
                }
                Err(err) => {
                    failed += 1;
                    emit_progress(index + 1, total, "failed", &display_name);
                    eprintln!("failed\t{}\tdownload: {err}", path.display());
                }
            },
            Ok(None) => {
                skipped += 1;
                emit_progress(index + 1, total, "skipped", &display_name);
                println!("skipped\t{}\tno confident artwork match", name);
            }
            Err(err) => {
                failed += 1;
                emit_progress(index + 1, total, "failed", &display_name);
                eprintln!("failed\t{}\tlookup: {err}", path.display());
            }
        }
    }
    println!("artwork result — repaired: {repaired}, skipped: {skipped}, failed: {failed}");
    Ok(())
}

fn emit_progress(done: usize, total: usize, state: &str, file: &str) {
    println!("ARTWORK_PROGRESS\t{done}\t{total}\t{state}\t{file}");
    let _ = std::io::Write::flush(&mut std::io::stdout());
}

#[derive(Clone)]
struct Candidate {
    image_url: String,
    label: String,
}

struct Resolver {
    client: reqwest::Client,
    last_musicbrainz_request: Option<Instant>,
    cache: HashMap<String, Option<Candidate>>,
}

impl Resolver {
    fn new(client: reqwest::Client) -> Self {
        Self {
            client,
            last_musicbrainz_request: None,
            cache: HashMap::new(),
        }
    }

    async fn resolve(&mut self, tag: &Tags) -> Result<Option<Candidate>> {
        let key = format!(
            "{}\u{1}{}\u{1}{}",
            normalise(&tag.artist),
            normalise(&tag.title),
            normalise(&tag.album)
        );
        if let Some(candidate) = self.cache.get(&key) {
            return Ok(candidate.clone());
        }
        if tag.artist.trim().is_empty() || tag.title.trim().is_empty() {
            self.cache.insert(key, None);
            return Ok(None);
        }

        self.wait_for_musicbrainz().await;
        let musicbrainz_result = if tag.album.trim().is_empty() {
            self.search_recording(tag).await.unwrap_or(None)
        } else {
            self.search_release_group(tag).await.unwrap_or(None)
        };
        let result = match musicbrainz_result {
            Some(candidate) => Some(candidate),
            None => self.search_itunes(tag).await?,
        };
        self.cache.insert(key, result.clone());
        Ok(result)
    }

    async fn wait_for_musicbrainz(&mut self) {
        if let Some(last) = self.last_musicbrainz_request {
            let elapsed = last.elapsed();
            if elapsed < Duration::from_secs(1) {
                tokio::time::sleep(Duration::from_secs(1) - elapsed).await;
            }
        }
        self.last_musicbrainz_request = Some(Instant::now());
    }

    async fn search_release_group(&self, tag: &Tags) -> Result<Option<Candidate>> {
        let query = format!(
            "artist:\"{}\" AND release:\"{}\"",
            escape_query(&tag.artist),
            escape_query(&tag.album)
        );
        let json = self
            .client
            .get(format!("{MUSICBRAINZ_URL}/release-group"))
            .query(&[
                ("query", query),
                ("fmt", "json".to_string()),
                ("limit", "5".to_string()),
            ])
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        let mut matches = Vec::new();
        for row in json
            .get("release-groups")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let score = row.get("score").and_then(Value::as_u64).unwrap_or(0);
            let title = row.get("title").and_then(Value::as_str).unwrap_or_default();
            let artist = artist_credit(row.get("artist-credit"));
            if score >= MIN_SCORE
                && normalise(title) == normalise(&tag.album)
                && artist_matches(&tag.artist, &artist)
            {
                let Some(mbid) = row.get("id").and_then(Value::as_str) else {
                    continue;
                };
                matches.push((
                    score,
                    Candidate {
                        image_url: format!("{COVER_ART_URL}/{mbid}/front-500"),
                        label: format!("MusicBrainz: {title}"),
                    },
                ));
            }
        }
        unique_best(matches)
    }

    async fn search_recording(&self, tag: &Tags) -> Result<Option<Candidate>> {
        let query = format!(
            "artist:\"{}\" AND recording:\"{}\"",
            escape_query(&tag.artist),
            escape_query(&tag.title)
        );
        let json = self
            .client
            .get(format!("{MUSICBRAINZ_URL}/recording"))
            .query(&[
                ("query", query),
                ("fmt", "json".to_string()),
                ("limit", "5".to_string()),
                ("inc", "release-groups".to_string()),
            ])
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;

        let mut matches = Vec::new();
        for row in json
            .get("recordings")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let score = row.get("score").and_then(Value::as_u64).unwrap_or(0);
            let title = row.get("title").and_then(Value::as_str).unwrap_or_default();
            let artist = artist_credit(row.get("artist-credit"));
            if score < MIN_SCORE
                || normalise(title) != normalise(&tag.title)
                || !artist_matches(&tag.artist, &artist)
            {
                continue;
            }
            let groups = row
                .get("release-groups")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            // Without album metadata, automatically choose only when the
            // recording resolves to exactly one release group.
            if groups.len() != 1 {
                continue;
            }
            let Some(group) = groups.first() else {
                continue;
            };
            let Some(mbid) = group.get("id").and_then(Value::as_str) else {
                continue;
            };
            let label = group.get("title").and_then(Value::as_str).unwrap_or(title);
            matches.push((
                score,
                Candidate {
                    image_url: format!("{COVER_ART_URL}/{mbid}/front-500"),
                    label: format!("MusicBrainz: {label}"),
                },
            ));
        }
        unique_best(matches)
    }

    async fn search_itunes(&self, tag: &Tags) -> Result<Option<Candidate>> {
        let term = format!("{} {}", tag.artist, tag.title);
        let json = self
            .client
            .get("https://itunes.apple.com/search")
            .query(&[
                ("term", term),
                ("entity", "song".to_string()),
                ("limit", "10".to_string()),
                ("country", "NZ".to_string()),
            ])
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        let mut matches = Vec::new();
        for row in json
            .get("results")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let artist = row
                .get("artistName")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let title = row
                .get("trackName")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let Some(mut image_url) = row
                .get("artworkUrl100")
                .and_then(Value::as_str)
                .map(str::to_string)
            else {
                continue;
            };
            if !artist_matches(&tag.artist, artist) || normalise(title) != normalise(&tag.title) {
                continue;
            }
            image_url = image_url.replace("/100x100bb", "/600x600bb");
            let mut score = 100u64;
            let collection = row
                .get("collectionName")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !tag.album.trim().is_empty() && normalise(collection) == normalise(&tag.album) {
                score += 20;
            } else if tag.album.trim().is_empty()
                && !collection.to_ascii_lowercase().contains("single")
            {
                // With no album tag, prefer a normal album over a same-song
                // single when duration and title are otherwise identical.
                score += 2;
            }
            if tag.duration_ms > 0.0 {
                if let Some(ms) = row.get("trackTimeMillis").and_then(Value::as_u64) {
                    let delta = (ms as f64 - tag.duration_ms).abs();
                    if delta <= 3000.0 {
                        score += 10;
                    } else if delta > 15000.0 {
                        continue;
                    }
                }
            }
            matches.push((
                score,
                Candidate {
                    image_url,
                    label: format!("Apple catalog: {}", collection),
                },
            ));
        }
        unique_best(matches)
    }

    async fn download(&self, image_url: &str) -> Result<Artwork> {
        let response = self
            .client
            .get(image_url)
            .send()
            .await?
            .error_for_status()?;
        let header_mime = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .unwrap_or_default()
            .to_string();
        let data = response.bytes().await?.to_vec();
        anyhow::ensure!(data.len() <= MAX_IMAGE_BYTES, "artwork image is too large");
        let mime_type = detect_mime(&data)
            .or_else(|| match header_mime.as_str() {
                "image/jpeg" => Some("image/jpeg"),
                "image/png" => Some("image/png"),
                "image/bmp" => Some("image/bmp"),
                _ => None,
            })
            .context("downloaded artwork is not JPEG, PNG, or BMP")?;
        Ok(Artwork {
            mime_type: mime_type.to_string(),
            data,
        })
    }
}

fn unique_best(mut matches: Vec<(u64, Candidate)>) -> Result<Option<Candidate>> {
    matches.sort_by(|a, b| b.0.cmp(&a.0));
    if matches.is_empty() {
        return Ok(None);
    }
    if matches.len() > 1 && matches[0].0 == matches[1].0 {
        return Ok(None);
    }
    Ok(matches.into_iter().next().map(|(_, candidate)| candidate))
}

fn artist_credit(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_array)
        .map(|credits| {
            credits
                .iter()
                .filter_map(|credit| {
                    credit.get("name").and_then(Value::as_str).or_else(|| {
                        credit
                            .get("artist")
                            .and_then(|artist| artist.get("name"))
                            .and_then(Value::as_str)
                    })
                })
                .collect::<Vec<_>>()
                .join(" & ")
        })
        .unwrap_or_default()
}

fn artist_matches(expected: &str, actual: &str) -> bool {
    let expected = normalise(expected);
    let actual = normalise(actual);
    !expected.is_empty()
        && !actual.is_empty()
        && (expected == actual || expected.contains(&actual) || actual.contains(&expected))
}

fn escape_query(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn normalise(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn detect_mime(data: &[u8]) -> Option<&'static str> {
    match data {
        [0xff, 0xd8, ..] => Some("image/jpeg"),
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [b'B', b'M', ..] => Some("image/bmp"),
        _ => None,
    }
}

fn embed(path: &Path, artwork: &Artwork) -> Result<()> {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    anyhow::ensure!(
        matches!(extension.as_str(), "mp3" | "m4a" | "mp4"),
        "unsupported audio type for {}",
        path.display()
    );
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("track");
    let temp = path.with_file_name(format!(
        ".{file_name}.iphonemagic-{}.tmp",
        std::process::id()
    ));
    std::fs::copy(path, &temp)
        .with_context(|| format!("copy {} to temporary file", path.display()))?;
    let result = (|| -> Result<()> {
        if extension == "mp3" {
            use id3::frame::{Picture, PictureType};
            use id3::{Content, TagLike};
            let mut tag =
                id3::no_tag_ok(id3::Tag::read_from_path(&temp))?.unwrap_or_else(id3::Tag::new);
            tag.add_frame(id3::Frame::with_content(
                "APIC",
                Content::Picture(Picture {
                    mime_type: artwork.mime_type.clone(),
                    picture_type: PictureType::CoverFront,
                    description: "iPhoneMagic".to_string(),
                    data: artwork.data.clone(),
                }),
            ));
            tag.write_to_path(&temp, id3::Version::Id3v24)?;
        } else {
            let mut tag = mp4ameta::Tag::read_from_path(&temp)?;
            let image = match artwork.mime_type.as_str() {
                "image/jpeg" => mp4ameta::Img::jpeg(artwork.data.clone()),
                "image/png" => mp4ameta::Img::png(artwork.data.clone()),
                "image/bmp" => mp4ameta::Img::bmp(artwork.data.clone()),
                _ => anyhow::bail!("unsupported artwork type {}", artwork.mime_type),
            };
            tag.set_artwork(image);
            tag.write_to_path(&temp)?;
        }
        let verified = if extension == "mp3" {
            id3::Tag::read_from_path(&temp)
                .ok()
                .is_some_and(|tag| tag.pictures().any(|picture| !picture.data.is_empty()))
        } else {
            mp4ameta::Tag::read_from_path(&temp)
                .ok()
                .is_some_and(|tag| tag.artworks().any(|image| !image.data.is_empty()))
        };
        anyhow::ensure!(verified, "embedded artwork verification failed");
        let permissions = std::fs::metadata(path)?.permissions();
        std::fs::set_permissions(&temp, permissions)?;
        std::fs::rename(&temp, path).with_context(|| format!("replace {}", path.display()))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalises_matching_names() {
        assert_eq!(normalise("The Chainsmokers"), "thechainsmokers");
        assert!(artist_matches("AC/DC", "ACDC"));
    }

    #[test]
    fn detects_common_image_types() {
        assert_eq!(detect_mime(&[0xff, 0xd8, 0xff]), Some("image/jpeg"));
        assert_eq!(detect_mime(&[0x89, b'P', b'N', b'G']), Some("image/png"));
        assert_eq!(detect_mime(b"BMhello"), Some("image/bmp"));
    }
}
