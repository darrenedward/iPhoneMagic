//! mobilebackup2: run an (incremental) device backup and look files up in it.

use std::future::Future;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Mutex;
use std::time::Instant;

use idevice::services::mobilebackup2::{
    BackupDelegate, BackupProgress, DirEntryInfo, FsBackupDelegate, MobileBackup2Client,
};
use idevice::{IdeviceError, IdeviceService};
use rusqlite::OptionalExtension;

use crate::device::DeviceLink;

/// FsBackupDelegate that prints progress so long backups don't look frozen.
struct PrintDelegate {
    fs: FsBackupDelegate,
    last_print: Mutex<Option<Instant>>,
    reusable: Mutex<Option<u64>>,
}

impl PrintDelegate {
    fn new() -> Self {
        Self {
            fs: FsBackupDelegate,
            last_print: Mutex::new(None),
            reusable: Mutex::new(None),
        }
    }
}

fn dir_size(p: &Path) -> u64 {
    let meta = match std::fs::symlink_metadata(p) {
        Ok(m) => m,
        Err(_) => return 0,
    };
    if !meta.is_dir() {
        return meta.len();
    }
    let mut total = 0;
    if let Ok(entries) = std::fs::read_dir(p) {
        for e in entries.flatten() {
            total += dir_size(&e.path());
        }
    }
    total
}

impl PrintDelegate {
    fn throttle_print(&self, p: &BackupProgress) {
        let mut last = self.last_print.lock().unwrap();
        let due = last.map_or(true, |t| t.elapsed().as_secs() >= 3);
        if !due {
            return;
        }
        *last = Some(Instant::now());
        let mib = p.session_bytes_done as f64 / 1048576.0;
        if p.overall_progress >= 0.0 {
            eprintln!("backup: {:.0}%  ({:.0} MiB)", p.overall_progress, mib);
        } else {
            eprintln!("backup: {mib:.0} MiB");
        }
    }
}

macro_rules! forward {
    ($name:ident, $($arg:ident: $ty:ty),*) => {
        fn $name<'a>(&'a self, $($arg: &'a $ty),*)
            -> Pin<Box<dyn Future<Output = Result<(), IdeviceError>> + Send + 'a>> {
            self.fs.$name($($arg),*)
        }
    };
}

impl BackupDelegate for PrintDelegate {
    fn get_free_disk_space(&self, path: &Path) -> u64 {
        let actual = self.fs.get_free_disk_space(path);
        // iOS aborts with MBErrorDomain/105 unless free space covers the whole
        // planned backup, but files already in the backup dir are overwritten
        // in place — they are effectively free for a re-run.
        let mut reusable = self.reusable.lock().unwrap();
        let size = *reusable.get_or_insert_with(|| dir_size(path));
        actual + size
    }
    fn open_file_read<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn Read + Send>, IdeviceError>> + Send + 'a>> {
        self.fs.open_file_read(path)
    }
    fn create_file_write<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn Write + Send>, IdeviceError>> + Send + 'a>>
    {
        self.fs.create_file_write(path)
    }
    forward!(create_dir_all, path: Path);
    forward!(remove, path: Path);
    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), IdeviceError>> + Send + 'a>> {
        self.fs.rename(from, to)
    }
    fn copy<'a>(
        &'a self,
        src: &'a Path,
        dst: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), IdeviceError>> + Send + 'a>> {
        self.fs.copy(src, dst)
    }
    fn exists<'a>(&'a self, path: &'a Path) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        self.fs.exists(path)
    }
    fn is_dir<'a>(&'a self, path: &'a Path) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        self.fs.is_dir(path)
    }
    fn list_dir<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<DirEntryInfo>, IdeviceError>> + Send + 'a>> {
        self.fs.list_dir(path)
    }
    fn on_file_received(&self, _path: &str, _file_count: u32) {}
    fn on_progress(&self, p: BackupProgress) {
        self.throttle_print(&p);
    }
}

/// Run a backup into `root/<udid>/` and return that device directory.
///
/// The first run is a full backup (can take a while); later runs only
/// transfer what changed because the device diffs against what the host
/// already reports on disk.
pub async fn run_backup(link: &DeviceLink, root: &Path) -> anyhow::Result<PathBuf> {
    let mut client = MobileBackup2Client::connect(&link.provider).await?;
    std::fs::create_dir_all(root)?;
    println!("backing up device {} into {}", link.udid, root.display());
    let res = client
        .backup_from_path(root, None, None, &PrintDelegate::new())
        .await?;
    if let Some(dict) = &res {
        if let Some(code) = dict.get("ErrorCode").and_then(|v| v.as_signed_integer()) {
            if code != 0 {
                let desc = dict
                    .get("ErrorDescription")
                    .and_then(|v| v.as_string())
                    .unwrap_or("unknown error");
                let hint = if code == 208 {
                    " — unlock the phone (keep it unlocked) and try again"
                } else {
                    ""
                };
                anyhow::bail!("backup failed ({code}): {desc}{hint}");
            }
        }
    }
    println!("backup complete");
    Ok(root.join(&link.udid))
}

/// Resolve a (domain, relative path) to its file inside a finished backup,
/// via the backup's Manifest.db.
pub fn backup_file(backup_dir: &Path, domain: &str, rel: &str) -> anyhow::Result<Option<PathBuf>> {
    let conn = rusqlite::Connection::open(backup_dir.join("Manifest.db"))?;
    let file_id: Option<String> = conn
        .query_row(
            "SELECT fileID FROM Files WHERE domain = ?1 AND relativePath = ?2",
            [domain, rel],
            |r| r.get(0),
        )
        .optional()?;
    Ok(file_id.map(|id| backup_dir.join(&id[..2]).join(id)))
}
