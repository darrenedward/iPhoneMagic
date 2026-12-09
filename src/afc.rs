//! Apple File Conduit (AFC) layer.
//!
//! Wraps `ios_core::services::afc::AfcClient` to provide a familiar
//! media browsing / import / export operations.
//!
//! The Windows manager starts `com.apple.mobile.afc2` (jailbroken) and falls back to
//! `com.apple.mobile.afc` (stock). On Linux we use ios-core, which uses the
//! `afc` feature flag to expose its AfcClient.

use std::path::Path;

use anyhow::{anyhow, Context as _};

use ios_core::services::afc::{AfcClient, AfcError};
use ios_core::{ConnectedDevice, ServiceStream};

/// The AFC service name used by ios-core and libimobiledevice (no "mobile." prefix).
pub const AFC_SERVICE_NAME: &str = ios_core::services::afc::SERVICE_NAME;
/// The original preferentially tries "com.apple.mobile.afc2" on jailbroken devices.
pub const AFC2_SERVICE_NAME: &str = "com.apple.mobile.afc2";

/// Convenience alias for the app's error type.
pub type AfcResult<T> = anyhow::Result<T>;

/// Public per-file summary used by the app for listing.
#[derive(Debug, Clone)]
pub struct FsEntry {
    pub full_path: String,
    pub is_dir: bool,
    pub name: String,
    pub file_size: Option<u64>,
    /// `st_mtime` from AFC stat (ns since epoch), when reported.
    pub mtime_ns: Option<u64>,
}

fn mtime_ns_of(si: &ios_core::services::afc::AfcFileInfo) -> Option<u64> {
    si.raw.get("st_mtime").and_then(|v| v.parse().ok())
}
#[allow(dead_code)]
impl FsEntry {
    pub fn base_name(&self) -> &str {
        &self.name
    }
}

/// OPEN AFC on a connected device. Chooses AFC2 (jailbreak) if possible, else AFC.
pub async fn open_conn(conn: &ConnectedDevice) -> AfcResult<AfcClient<ServiceStream>> {
    let stream = match conn.connect_service(AFC2_SERVICE_NAME).await {
        Ok(s) => s,
        Err(_) => conn
            .connect_service(AFC_SERVICE_NAME)
            .await
            .with_context(|| format!("could not open {AFC_SERVICE_NAME}"))?,
    };
    let afc = AfcClient::new(stream);
    Ok(afc)
}

/// Recursively scan a device directory tree; returns paths + file metadata.
pub async fn scan_media(conn: &ConnectedDevice, media_root: &str) -> AfcResult<Vec<FsEntry>> {
    let mut afc = open_conn(conn)
        .await
        .with_context(|| format!("open afc service for {media_root}"))?;

    if !media_root.starts_with('/') {
        anyhow::bail!("media path must start with '/', got: {}", media_root);
    }

    let mut out = Vec::new();
    let mut stack = vec![media_root.to_owned()];

    while let Some(dir) = stack.pop() {
        scan_dir(&mut afc, &dir, &mut out, &mut stack)
            .await
            .with_context(|| format!("scan_dir {dir} failed"))?;
    }

    Ok(out)
}

async fn scan_dir(
    afc: &mut AfcClient<ServiceStream>,
    path: &str,
    out: &mut Vec<FsEntry>,
    stack: &mut Vec<String>,
) -> AfcResult<()> {
    let entries = afc
        .list_dir(path)
        .await
        .map_err(|e: AfcError| anyhow!("list_dir('{}'): {}", path, e))?;

    let joiner = if path.ends_with('/') {
        path.to_string()
    } else {
        format!("{}/", path)
    };

    for raw in entries {
        if raw == "." || raw == ".." {
            continue;
        }
        let entry_path = format!("{}{}", joiner, raw);

        // Determine if directory by stat_info, else by trying list_dir.
        let stat_info = afc.stat_info(&entry_path).await;
        let is_dir = match stat_info {
            Ok(ref si) => match si.file_type.as_deref() {
                Some(t) => matches!(t, "S_IFDIR" | "Directory" | "dir"),
                None => afc.list_dir(&entry_path).await.is_ok(),
            },
            Err(_) => afc.list_dir(&entry_path).await.is_ok(),
        };

        let name = entry_path.rsplit('/').next().unwrap_or("").to_string();

        let mtime_ns = stat_info.as_ref().ok().and_then(mtime_ns_of);
        out.push(FsEntry {
            full_path: entry_path.clone(),
            is_dir,
            name,
            file_size: match stat_info {
                Ok(si) => si.size,
                Err(_) => None,
            },
            mtime_ns,
        });

        if is_dir {
            stack.push(entry_path);
        }
    }
    Ok(())
}

/// List a single device directory (no recursion). Used by the Photos grid,
/// where a recursive scan of a camera roll would take far too long.
pub async fn list_dir_flat(conn: &ConnectedDevice, path: &str) -> AfcResult<Vec<FsEntry>> {
    let mut afc = open_conn(conn)
        .await
        .with_context(|| format!("open afc service for {path}"))?;
    if !path.starts_with('/') {
        anyhow::bail!("media path must start with '/', got: {}", path);
    }

    let names = afc
        .list_dir(path)
        .await
        .map_err(|e: AfcError| anyhow!("list_dir('{}'): {}", path, e))?;
    let joiner = if path.ends_with('/') {
        path.to_string()
    } else {
        format!("{path}/")
    };

    let mut out = Vec::new();
    for name in names {
        if name == "." || name == ".." {
            continue;
        }
        let full_path = format!("{joiner}{name}");
        let stat = afc.stat_info(&full_path).await;
        let is_dir = match stat {
            Ok(ref si) => match si.file_type.as_deref() {
                Some(t) => matches!(t, "S_IFDIR" | "Directory" | "dir"),
                None => afc.list_dir(&full_path).await.is_ok(),
            },
            Err(_) => afc.list_dir(&full_path).await.is_ok(),
        };
        let mtime_ns = stat.as_ref().ok().and_then(mtime_ns_of);
        out.push(FsEntry {
            full_path,
            is_dir,
            name,
            file_size: stat.ok().and_then(|si| si.size),
            mtime_ns,
        });
    }
    out.sort_by(|a, b| {
        (!a.is_dir, a.name.to_ascii_lowercase()).cmp(&(!b.is_dir, b.name.to_ascii_lowercase()))
    });
    Ok(out)
}

/// Push a local file to the device at `remote_path` using AFC.
pub async fn push_file(
    afc: &mut AfcClient<ServiceStream>,
    local: &Path,
    remote_path: &str,
) -> AfcResult<()> {
    let data = std::fs::read(local).map_err(|e| anyhow!("read local {:?}: {}", local, e))?;
    afc.write_file(remote_path, &data)
        .await
        .map_err(|e: AfcError| anyhow!("afc write {}: {}", remote_path, e))?;
    Ok(())
}

/// Pull a device file into memory as bytes.
pub async fn pull_file(
    afc: &mut AfcClient<ServiceStream>,
    remote_path: &str,
) -> AfcResult<Vec<u8>> {
    afc.read_file(remote_path)
        .await
        .map(|b| b.to_vec())
        .map_err(|e: AfcError| anyhow!("afc read {}: {}", remote_path, e))
}

/// Stream-download a whole file to disk in chunks (videos can be
/// far larger than the whole-file helpers' in-memory ceiling).
pub async fn download_file_to(conn: &ConnectedDevice, remote: &str, local: &Path) -> AfcResult<()> {
    use std::io::Write;
    let mut afc = open_conn(conn).await?;
    let fd = afc
        .open_file(remote, <AfcClient<ServiceStream>>::FILE_MODE_READ_ONLY)
        .await
        .map_err(|e: AfcError| anyhow!("afc open {}: {}", remote, e))?;
    if let Some(parent) = local.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let result = async {
        let mut out = std::fs::File::create(local)?;
        let mut offset = 0u64;
        loop {
            let bytes = match tokio::time::timeout(
                std::time::Duration::from_secs(30),
                afc.pread(fd, 1 << 20, offset),
            )
            .await
            {
                Ok(r) => r.map_err(|e: AfcError| anyhow!("afc pread {}: {}", remote, e))?,
                Err(_) => anyhow::bail!(
                    "timed out reading {} at offset {} (phone asleep?)",
                    remote,
                    offset
                ),
            };
            if bytes.is_empty() {
                break;
            }
            out.write_all(&bytes)?;
            offset += bytes.len() as u64;
        }
        Ok::<(), anyhow::Error>(())
    }
    .await;
    let _ = afc.close_file(fd).await;
    result?;
    Ok(())
}

/// Pull a camera-roll preview from iOS's thumbnail cache.
///
/// iOS mirrors every `/DCIM/...` asset at
/// `/PhotoData/Thumbnails/V2/DCIM/...` as a directory of JPEG previews
/// (`5005.JPG` on current iOS). Using it gives the Photos grid real image
/// content without pulling multi-megabyte originals, and it transparently
/// handles HEIC (the preview itself is JPEG).
pub async fn pull_photo_thumbnail(
    conn: &ConnectedDevice,
    photo_path: &str,
) -> AfcResult<Option<Vec<u8>>> {
    let mut afc = open_conn(conn).await?;
    photo_thumbnail_with(&mut afc, photo_path).await
}

async fn photo_thumbnail_with(
    afc: &mut AfcClient<ServiceStream>,
    photo_path: &str,
) -> AfcResult<Option<Vec<u8>>> {
    if !photo_path.starts_with("/DCIM/") {
        return Ok(None);
    }
    let thumb_dir = format!("/PhotoData/Thumbnails/V2{photo_path}");
    let names = match afc.list_dir(&thumb_dir).await {
        Ok(names) => names,
        // Some assets (e.g. recent imports) have no cached preview yet.
        Err(_) => return Ok(None),
    };
    let Some(name) = names
        .into_iter()
        .filter(|n| {
            let lower = n.to_ascii_lowercase();
            lower.ends_with(".jpg") || lower.ends_with(".jpeg") || lower.ends_with(".png")
        })
        .max_by_key(|n| thumb_size_score(n))
    else {
        return Ok(None);
    };
    let remote = format!("{thumb_dir}/{name}");
    Ok(Some(pull_file(afc, &remote).await?))
}

/// `5005.JPG` → 5005, so the largest cached preview wins if iOS ever stores
/// more than one size.
fn thumb_size_score(name: &str) -> u32 {
    name.trim_end_matches(|c: char| !c.is_ascii_digit())
        .parse()
        .unwrap_or(0)
}
