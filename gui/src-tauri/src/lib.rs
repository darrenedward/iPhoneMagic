//! iPhoneMagic GUI backend — drives the `iphonemagic` CLI binary.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// usbmuxd/lockdown services are stateful. Do not let the four-second device
// status poll open a second CLI session while a music, photo, or Contacts
// operation is using the phone.
static DEVICE_CLI_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn device_cli_lock() -> &'static Mutex<()> {
    DEVICE_CLI_LOCK.get_or_init(|| Mutex::new(()))
}

fn cli_path() -> Result<PathBuf, String> {
    if let Ok(p) = std::env::var("IPHONEMAGIC_BIN") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Ok(p);
        }
    }
    // dev layout: gui/src-tauri -> ../iphonemagic/target/{release,debug}
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let tool_root = manifest
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.to_path_buf())
        .ok_or("cannot locate repo root")?
        .join("iphonemagic/target");
    let mut candidates = vec![
        // Prefer the CLI built from this checkout when running from source.
        tool_root.join("debug/iphonemagic"),
        tool_root.join("release/iphonemagic"),
    ];
    // Packaged builds keep the CLI beside the GUI binary.
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("iphonemagic"));
            candidates.push(dir.join("../iphonemagic"));
        }
    }
    candidates.push(PathBuf::from("/usr/local/bin/iphonemagic"));
    candidates.push(PathBuf::from("/usr/bin/iphonemagic"));
    for c in candidates {
        if c.is_file() {
            return Ok(c);
        }
    }
    Err("iphonemagic binary not found; run `cargo build --release` in the iphonemagic dir".into())
}

fn run_cli(args: &[&str]) -> Result<String, String> {
    let _device_guard = device_cli_lock()
        .lock()
        .map_err(|_| "device operation lock was poisoned".to_string())?;
    run_cli_unlocked(args)
}

fn run_cli_unlocked(args: &[&str]) -> Result<String, String> {
    let bin = cli_path()?;
    let out = Command::new(&bin)
        .args(args)
        .output()
        .map_err(|e| format!("failed to run {}: {e}", bin.display()))?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.stderr.is_empty() {
        let err = String::from_utf8_lossy(&out.stderr);
        text.push_str("\n[stderr]\n");
        text.push_str(&err);
    }
    if !out.status.success() {
        return Err(text.trim().to_string());
    }
    Ok(text)
}

fn run_cli_with_timeout(
    args: &[&str],
    timeout: Duration,
    timeout_context: &str,
) -> Result<String, String> {
    let _device_guard = device_cli_lock()
        .lock()
        .map_err(|_| "device operation lock was poisoned".to_string())?;
    let bin = cli_path()?;
    let mut command = Command::new(&bin);
    command.args(args);
    run_command_with_timeout(
        command,
        timeout,
        &format!("failed to run {}", bin.display()),
        timeout_context,
    )
}

fn run_command_with_timeout(
    mut command: Command,
    timeout: Duration,
    spawn_context: &str,
    timeout_context: &str,
) -> Result<String, String> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{spawn_context}: {e}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "failed to capture command stdout".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "failed to capture command stderr".to_string())?;
    // Drain both pipes while the process is running. Waiting for exit before
    // reading would deadlock when a large contact list fills the OS pipe.
    let stdout_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut pipe = stdout;
        let _ = pipe.read_to_end(&mut bytes);
        bytes
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut pipe = stderr;
        let _ = pipe.read_to_end(&mut bytes);
        bytes
    });
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout = stdout_reader.join().unwrap_or_default();
                let stderr = stderr_reader.join().unwrap_or_default();
                let mut text = String::from_utf8_lossy(&stdout).into_owned();
                if !stderr.is_empty() {
                    text.push_str("\n[stderr]\n");
                    text.push_str(&String::from_utf8_lossy(&stderr));
                }
                if !status.success() {
                    return Err(text.trim().to_string());
                }
                return Ok(text);
            }
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(format!(
                    "{timeout_context} after {} seconds",
                    timeout.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(250)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(format!("failed while waiting for device command: {error}"));
            }
        }
    }
}

async fn run_blocking<T, F>(task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|e| format!("background task failed: {e}"))?
}

async fn run_cli_async(args: Vec<String>) -> Result<String, String> {
    run_blocking(move || {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        run_cli(&refs)
    })
    .await
}

#[derive(serde::Serialize)]
struct DeviceStatus {
    present: bool,
    name: Option<String>,
    model: Option<String>,
    version: Option<String>,
    udid: Option<String>,
    charging: Option<bool>,
    battery_level: Option<u8>,
    external_connected: Option<bool>,
    fully_charged: Option<bool>,
}

#[derive(serde::Serialize)]
struct OverviewCounts {
    local_music: Option<usize>,
    phone_music: Option<usize>,
    local_photos: Option<usize>,
    phone_photos: Option<usize>,
    local_contacts: Option<usize>,
    phone_contacts: Option<usize>,
}

fn parse_device_info(text: &str) -> DeviceStatus {
    let mut status = DeviceStatus {
        present: true,
        name: None,
        model: None,
        version: None,
        udid: None,
        charging: None,
        battery_level: None,
        external_connected: None,
        fully_charged: None,
    };
    for line in text.split("\n[stderr]\n").next().unwrap_or("").lines() {
        let (key, value) = match line.split_once(": ") {
            Some(kv) => kv,
            None => continue,
        };
        let value = value.trim();
        match key.trim() {
            "DeviceName" => status.name = Some(value.to_string()),
            "ProductType" => status.model = Some(value.to_string()),
            "ProductVersion" => status.version = Some(value.to_string()),
            "UDID" => status.udid = Some(value.to_string()),
            "BatteryIsCharging" => {
                status.charging = match value.to_ascii_lowercase().as_str() {
                    "true" | "yes" | "1" => Some(true),
                    "false" | "no" | "0" => Some(false),
                    _ => None,
                }
            }
            "BatteryCurrentCapacity" | "BatteryLevel" => {
                status.battery_level = value.parse::<u8>().ok().map(|level| level.min(100));
            }
            "ExternalConnected" => {
                status.external_connected = match value.to_ascii_lowercase().as_str() {
                    "true" | "yes" | "1" => Some(true),
                    "false" | "no" | "0" => Some(false),
                    _ => None,
                }
            }
            "FullyCharged" => {
                status.fully_charged = match value.to_ascii_lowercase().as_str() {
                    "true" | "yes" | "1" => Some(true),
                    "false" | "no" | "0" => Some(false),
                    _ => None,
                }
            }
            _ => {}
        }
    }
    status
}

#[tauri::command]
async fn device_status() -> Result<DeviceStatus, String> {
    run_blocking(|| {
        let output = run_cli_with_timeout(
            &["info"],
            Duration::from_secs(10),
            "device status query timed out",
        );
        Ok(output
            .map(|text| parse_device_info(&text))
            .unwrap_or(DeviceStatus {
                present: false,
                name: None,
                model: None,
                version: None,
                udid: None,
                charging: None,
                battery_level: None,
                external_connected: None,
                fully_charged: None,
            }))
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::time::Duration;

    use super::{
        friendly_contacts_apply_error, friendly_contacts_error, parse_contact_device_source,
        parse_device_info, parse_phone_contacts_json, parse_phone_photo_list, parse_photo_albums,
        run_command_with_timeout,
    };

    #[test]
    fn parses_charging_state_from_device_info() {
        let status =
            parse_device_info("DeviceName: Darren's iPhone\nBatteryIsCharging: true\nUDID: abc\n");

        assert!(status.present);
        assert_eq!(status.charging, Some(true));
        assert_eq!(status.name.as_deref(), Some("Darren's iPhone"));
    }

    #[test]
    fn missing_charging_state_is_unknown_not_false() {
        let status = parse_device_info("DeviceName: Darren's iPhone\n");

        assert_eq!(status.charging, None);
    }

    #[test]
    fn distinguishes_full_connected_phone_from_not_connected() {
        let status = parse_device_info(
            "DeviceName: Darren's iPhone\nBatteryCurrentCapacity: 100\nBatteryIsCharging: false\nExternalConnected: true\nFullyCharged: true\n",
        );

        assert_eq!(status.battery_level, Some(100));
        assert_eq!(status.charging, Some(false));
        assert_eq!(status.external_connected, Some(true));
        assert_eq!(status.fully_charged, Some(true));
    }

    #[test]
    fn parses_icloud_contact_source_without_leaking_stderr_into_json() {
        let source = parse_contact_device_source(
            "{\"source\":\"iCloud\",\"usb_sync_available\":false}\n[stderr]\nignored\n",
        )
        .expect("source should parse");

        assert_eq!(source["source"], "iCloud");
        assert_eq!(source["usb_sync_available"], false);
    }

    #[test]
    fn does_not_claim_a_closed_write_session_proves_the_phone_was_locked() {
        let message = friendly_contacts_apply_error("device socket closed unexpectedly");

        assert!(message.contains("does not prove the phone was locked"));
        assert!(message.contains("closed or rejected"));
    }

    #[test]
    fn explains_when_an_old_cli_rejects_a_phone_contact_deletion() {
        let message = friendly_contacts_apply_error(
            "Error: deleting contacts over mobilesync is not supported yet (1 requested); nothing was applied",
        );

        assert!(message.contains("active iPhoneMagic CLI"));
        assert!(message.contains("no changes were applied"));
    }

    #[test]
    fn drains_large_command_output_before_waiting_for_exit() {
        let mut command = Command::new("sh");
        command.args(["-c", "head -c 200000 /dev/zero"]);
        let output = run_command_with_timeout(
            command,
            Duration::from_secs(2),
            "test command failed",
            "test command timed out",
        )
        .expect("large command output should not deadlock");

        assert_eq!(output.len(), 200_000);
    }

    #[test]
    fn parses_phone_photo_rows_without_treating_the_header_as_a_photo() {
        let rows = parse_phone_photo_list(
            "2 photo/video file(s) in /DCIM\n      12 KiB  /DCIM/100APPLE/IMG_0001.JPG\n       4 KiB  /DCIM/100APPLE/IMG_0002.PNG\n",
        );

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "IMG_0001.JPG");
        assert_eq!(rows[0].relative, "100APPLE/IMG_0001.JPG");
        assert_eq!(rows[0].size, 12 * 1024);
    }

    #[test]
    fn parses_album_membership_rows() {
        let albums = parse_photo_albums(
            "ALBUM\t12\tTrips\tuuid\t2\nMEMBER\t12\t/DCIM/100APPLE/IMG_0001.JPG\n",
        );

        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].title, "Trips");
        assert_eq!(albums[0].count, 2);
        assert_eq!(albums[0].photo_ids, vec!["/DCIM/100APPLE/IMG_0001.JPG"]);
    }

    #[test]
    fn explains_contact_backup_storage_failure_without_leaking_paths() {
        let message = friendly_contacts_error(
            "ErrorCode 105: Insufficient free disk space at /tmp/private-backup",
        );

        assert!(message.contains("not enough free space"));
        assert!(!message.contains("/tmp/private-backup"));
    }

    #[test]
    fn explains_contact_read_timeout() {
        let message = friendly_contacts_error("phone contact read timed out after 120 seconds");

        assert!(message.contains("timed out"));
    }

    #[test]
    fn parses_live_phone_contacts_json_and_ignores_stderr() {
        let contacts =
            parse_phone_contacts_json("[]\n[stderr]\nmobilesync: session finished cleanly\n")
                .expect("live contact JSON should parse");

        assert_eq!(contacts, serde_json::json!([]));
    }
}

#[tauri::command]
async fn device_present() -> Result<bool, String> {
    match run_cli_async(vec!["pair".into()]).await {
        Ok(_) => Ok(true),
        Err(_) => Ok(false),
    }
}

fn config_file() -> Result<PathBuf, String> {
    let home = std::env::var("HOME").map_err(|_| "HOME not set")?;
    Ok(PathBuf::from(home).join(".config/iphonemagic-gui/config"))
}

fn open_on_connect_file() -> Result<PathBuf, String> {
    Ok(config_file()?.with_file_name("open-on-connect"))
}

fn device_monitor_lock_file() -> Result<PathBuf, String> {
    Ok(config_file()?.with_file_name("device-monitor.pid"))
}

fn device_monitor_autostart_file() -> Result<PathBuf, String> {
    let home = std::env::var("HOME").map_err(|_| "HOME not set")?;
    Ok(PathBuf::from(home)
        .join(".config")
        .join("autostart")
        .join("iPhoneMagic-device-monitor.desktop"))
}

fn open_on_connect_enabled() -> Result<bool, String> {
    let path = open_on_connect_file()?;
    match std::fs::read_to_string(path) {
        Ok(value) => Ok(value.trim() == "true"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("read connection setting: {error}")),
    }
}

fn write_device_monitor_autostart(enabled: bool) -> Result<(), String> {
    let path = device_monitor_autostart_file()?;
    if !enabled {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("remove device monitor autostart: {error}")),
        }
        return Ok(());
    }

    std::fs::create_dir_all(path.parent().ok_or("bad autostart path")?)
        .map_err(|error| format!("create autostart directory: {error}"))?;
    let contents = "[Desktop Entry]\nType=Application\nName=iPhoneMagic device monitor\nComment=Open iPhoneMagic when an iPhone connects\nExec=iphonemagic-gui --device-monitor\nTerminal=false\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n";
    std::fs::write(path, contents)
        .map_err(|error| format!("write device monitor autostart: {error}"))
}

fn device_monitor_process_exists(pid: u32) -> bool {
    let cmdline = match std::fs::read(PathBuf::from("/proc").join(pid.to_string()).join("cmdline"))
    {
        Ok(value) => String::from_utf8_lossy(&value).replace('\0', " "),
        Err(_) => return false,
    };
    cmdline.contains("iphonemagic-gui") && cmdline.contains("--device-monitor")
}

fn acquire_device_monitor_lock() -> Result<Option<PathBuf>, String> {
    let path = device_monitor_lock_file()?;
    std::fs::create_dir_all(path.parent().ok_or("bad monitor lock path")?)
        .map_err(|error| format!("create monitor config directory: {error}"))?;

    for _ in 0..2 {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                use std::io::Write;
                file.write_all(std::process::id().to_string().as_bytes())
                    .map_err(|error| format!("write monitor lock: {error}"))?;
                return Ok(Some(path));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let pid = std::fs::read_to_string(&path)
                    .ok()
                    .and_then(|value| value.trim().parse::<u32>().ok());
                if pid.is_some_and(device_monitor_process_exists) {
                    return Ok(None);
                }
                let _ = std::fs::remove_file(&path);
            }
            Err(error) => return Err(format!("create monitor lock: {error}")),
        }
    }
    Ok(None)
}

fn gui_process_is_running() -> bool {
    let entries = match std::fs::read_dir("/proc") {
        Ok(entries) => entries,
        Err(_) => return false,
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        if name.to_string_lossy().parse::<u32>().is_err() {
            return false;
        }
        let cmdline = match std::fs::read(entry.path().join("cmdline")) {
            Ok(value) => String::from_utf8_lossy(&value).replace('\0', " "),
            Err(_) => return false,
        };
        cmdline.contains("iphonemagic-gui") && !cmdline.contains("--device-monitor")
    })
}

fn monitor_device_is_present() -> bool {
    run_cli_with_timeout(
        &["info"],
        Duration::from_secs(10),
        "device monitor status query timed out",
    )
    .map(|text| parse_device_info(&text).present)
    .unwrap_or(false)
}

fn start_device_monitor() -> Result<(), String> {
    if !open_on_connect_enabled()? {
        return Ok(());
    }
    let executable = std::env::current_exe()
        .map_err(|error| format!("locate iPhoneMagic executable: {error}"))?;
    Command::new(executable)
        .arg("--device-monitor")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("start device monitor: {error}"))
}

/// Runs outside the Tauri window process when the user opts into opening the
/// app on USB connection. It stays local to the current desktop user and is
/// deliberately quiet while the setting is disabled.
pub fn run_device_monitor() {
    let lock_path = match acquire_device_monitor_lock() {
        Ok(Some(path)) => path,
        Ok(None) | Err(_) => return,
    };

    let mut was_present = false;
    loop {
        if !open_on_connect_enabled().unwrap_or(false) {
            break;
        }

        let present = monitor_device_is_present();
        if present && !was_present && !gui_process_is_running() {
            if let Ok(executable) = std::env::current_exe() {
                let _ = Command::new(executable)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            }
        }
        was_present = present;
        std::thread::sleep(Duration::from_secs(4));
    }

    let _ = std::fs::remove_file(lock_path);
}

#[tauri::command]
fn get_open_on_connect() -> Result<bool, String> {
    open_on_connect_enabled()
}

#[tauri::command]
fn set_open_on_connect(enabled: bool) -> Result<(), String> {
    let file = open_on_connect_file()?;
    std::fs::create_dir_all(file.parent().ok_or("bad config path")?)
        .map_err(|error| format!("create connection config directory: {error}"))?;
    std::fs::write(&file, if enabled { "true\n" } else { "false\n" })
        .map_err(|error| format!("write connection setting: {error}"))?;
    write_device_monitor_autostart(enabled)?;
    if enabled {
        if let Err(error) = start_device_monitor() {
            let _ = std::fs::write(&file, "false\n");
            let _ = write_device_monitor_autostart(false);
            return Err(error);
        }
    }
    Ok(())
}

#[tauri::command]
fn focus_main_window(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "main window not found".to_string())?;
    window
        .show()
        .map_err(|error| format!("show main window: {error}"))?;
    window
        .set_focus()
        .map_err(|error| format!("focus main window: {error}"))
}

#[tauri::command]
fn get_music_folder() -> Result<Option<String>, String> {
    let path = config_file()?;
    match std::fs::read_to_string(&path) {
        Ok(s) => {
            let t = s.trim();
            Ok(if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            })
        }
        Err(_) => Ok(None),
    }
}

#[tauri::command]
fn set_music_folder(path: String) -> Result<(), String> {
    let file = config_file()?;
    std::fs::create_dir_all(file.parent().ok_or("bad config path")?)
        .map_err(|e| format!("create config dir: {e}"))?;
    std::fs::write(&file, path).map_err(|e| format!("write config: {e}"))
}

fn photos_config_file() -> Result<PathBuf, String> {
    let file = config_file()?;
    Ok(file.with_file_name("photos-folder"))
}

#[tauri::command]
fn get_photos_folder() -> Result<Option<String>, String> {
    let path = photos_config_file()?;
    match std::fs::read_to_string(&path) {
        Ok(s) => {
            let value = s.trim();
            Ok((!value.is_empty()).then(|| value.to_string()))
        }
        Err(_) => Ok(None),
    }
}

#[tauri::command]
fn set_photos_folder(path: String) -> Result<(), String> {
    let file = photos_config_file()?;
    std::fs::create_dir_all(file.parent().ok_or("bad config path")?)
        .map_err(|e| format!("create photo config dir: {e}"))?;
    std::fs::write(&file, path).map_err(|e| format!("write photo config: {e}"))
}

fn photos_sync_mode_file() -> Result<PathBuf, String> {
    let file = config_file()?;
    Ok(file.with_file_name("photos-sync-mode"))
}

#[tauri::command]
fn get_photos_sync_mode() -> Result<String, String> {
    let path = photos_sync_mode_file()?;
    let mode = std::fs::read_to_string(&path).unwrap_or_default();
    Ok(if mode.trim() == "two-way" {
        "two-way".into()
    } else {
        "phone-to-local".into()
    })
}

#[tauri::command]
fn set_photos_sync_mode(mode: String) -> Result<(), String> {
    let value = match mode.trim() {
        "two-way" => "two-way",
        "phone-to-local" => "phone-to-local",
        _ => return Err("unsupported photo sync mode".into()),
    };
    let file = photos_sync_mode_file()?;
    std::fs::create_dir_all(file.parent().ok_or("bad config path")?)
        .map_err(|e| format!("create photo config dir: {e}"))?;
    std::fs::write(&file, value).map_err(|e| format!("write photo sync config: {e}"))
}

fn contacts_config_file() -> Result<PathBuf, String> {
    let file = config_file()?;
    Ok(file.with_file_name("contacts-folder"))
}

#[tauri::command]
fn get_contacts_folder() -> Result<Option<String>, String> {
    let path = contacts_config_file()?;
    match std::fs::read_to_string(&path) {
        Ok(s) => {
            let value = s.trim();
            Ok((!value.is_empty()).then(|| value.to_string()))
        }
        Err(_) => Ok(None),
    }
}

#[tauri::command]
fn set_contacts_folder(path: String) -> Result<(), String> {
    let file = contacts_config_file()?;
    std::fs::create_dir_all(file.parent().ok_or("bad config path")?)
        .map_err(|e| format!("create contacts config dir: {e}"))?;
    std::fs::write(&file, path).map_err(|e| format!("write contacts config: {e}"))
}

fn contacts_sync_mode_file() -> Result<PathBuf, String> {
    let file = config_file()?;
    Ok(file.with_file_name("contacts-sync-mode"))
}

#[tauri::command]
fn get_contacts_sync_mode() -> Result<String, String> {
    let path = contacts_sync_mode_file()?;
    let mode = std::fs::read_to_string(&path).unwrap_or_default();
    Ok(match mode.trim() {
        "local-to-phone" => "local-to-phone".into(),
        "two-way" => "two-way".into(),
        _ => "two-way".into(),
    })
}

#[tauri::command]
fn set_contacts_sync_mode(mode: String) -> Result<(), String> {
    let value = match mode.trim() {
        "phone-to-local" => "phone-to-local",
        "local-to-phone" => "local-to-phone",
        "two-way" => "two-way",
        _ => return Err("unsupported contacts sync mode".into()),
    };
    let file = contacts_sync_mode_file()?;
    std::fs::create_dir_all(file.parent().ok_or("bad config path")?)
        .map_err(|e| format!("create contacts sync config dir: {e}"))?;
    std::fs::write(&file, value).map_err(|e| format!("write contacts sync config: {e}"))
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct ContactSource {
    id: String,
    provider: String,
    label: String,
    path: String,
    kind: String,
    importable: bool,
    detail: String,
}

fn home_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn xdg_path(variable: &str, fallback: &str) -> Option<PathBuf> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .or_else(|| home_path().map(|home| home.join(fallback)))
}

fn push_unique_path(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if path.exists() && !paths.iter().any(|candidate| candidate == &path) {
        paths.push(path);
    }
}

fn collect_matching_files(root: &std::path::Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            collect_matching_files(&path, depth + 1, out);
        } else if file_type.is_file()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .map(|name| name.eq_ignore_ascii_case("abook.sqlite"))
                .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

fn command_exists(command: &str) -> bool {
    Command::new("sh")
        .args([
            "-c",
            "command -v \"$1\" >/dev/null 2>&1",
            "iphonemagic",
            command,
        ])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn desktop_file_exists(names: &[&str]) -> bool {
    let mut roots = Vec::new();
    if let Some(data_home) = xdg_path("XDG_DATA_HOME", ".local/share") {
        roots.push(data_home.join("applications"));
    }
    let data_dirs =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    roots.extend(
        data_dirs
            .split(':')
            .map(|dir| PathBuf::from(dir).join("applications")),
    );
    names
        .iter()
        .any(|name| roots.iter().any(|root| root.join(name).is_file()))
}

fn detected_contact_sources() -> Vec<ContactSource> {
    let mut sources = Vec::new();
    let mut thunderbird_roots = Vec::new();
    if let Some(home) = home_path() {
        push_unique_path(&mut thunderbird_roots, home.join(".thunderbird"));
        push_unique_path(
            &mut thunderbird_roots,
            home.join(".var/app/org.mozilla.Thunderbird/.thunderbird"),
        );
        push_unique_path(
            &mut thunderbird_roots,
            home.join(".var/app/org.mozilla.Thunderbird/config/thunderbird"),
        );
    }
    if let Some(config) = xdg_path("XDG_CONFIG_HOME", ".config") {
        push_unique_path(&mut thunderbird_roots, config.join("thunderbird"));
    }
    if let Some(data) = xdg_path("XDG_DATA_HOME", ".local/share") {
        push_unique_path(&mut thunderbird_roots, data.join("thunderbird"));
    }
    let mut thunderbird_books = Vec::new();
    for root in &thunderbird_roots {
        collect_matching_files(root, 0, &mut thunderbird_books);
    }
    thunderbird_books.sort();
    thunderbird_books.dedup();
    for book in thunderbird_books {
        let profile = book
            .parent()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .unwrap_or("profile");
        let path = book.to_string_lossy().into_owned();
        sources.push(ContactSource {
            id: format!("thunderbird:{path}"),
            provider: "thunderbird".into(),
            label: format!("Thunderbird — {profile}"),
            path,
            kind: "thunderbird-sqlite".into(),
            importable: true,
            detail: "Native address book detected; imported read-only into iPhoneMagic.".into(),
        });
    }
    if sources.is_empty()
        && (command_exists("thunderbird")
            || desktop_file_exists(&["thunderbird.desktop", "org.mozilla.Thunderbird.desktop"]))
    {
        sources.push(ContactSource {
            id: "thunderbird:profile-not-found".into(),
            provider: "thunderbird".into(),
            label: "Thunderbird — profile not found".into(),
            path: String::new(),
            kind: "thunderbird-profile".into(),
            importable: false,
            detail: "Thunderbird is installed, but no abook.sqlite was found. Export a vCard or LDIF file and import it manually.".into(),
        });
    }

    let mut mailcraft_roots = Vec::new();
    if let Some(home) = home_path() {
        push_unique_path(&mut mailcraft_roots, home.join(".config/mailcraft"));
        push_unique_path(&mut mailcraft_roots, home.join(".local/share/mailcraft"));
        push_unique_path(
            &mut mailcraft_roots,
            home.join(".var/app/com.mailcraft.MailCraft/.config/mailcraft"),
        );
    }
    if let Some(config) = xdg_path("XDG_CONFIG_HOME", ".config") {
        push_unique_path(&mut mailcraft_roots, config.join("mailcraft"));
    }
    if let Some(root) = mailcraft_roots.into_iter().find(|root| root.is_dir()) {
        let path = root.to_string_lossy().into_owned();
        sources.push(ContactSource {
            id: format!("mailcraft:{path}"),
            provider: "mailcraft".into(),
            label: "Mailcraft — local data".into(),
            path,
            kind: "mailcraft-data".into(),
            importable: false,
            detail: "Mailcraft detected. Use Mailcraft's contact export, then import vCard or Outlook CSV here; its private mailbox format is not modified.".into(),
        });
    } else if command_exists("mailcraft") || desktop_file_exists(&["mailcraft.desktop"]) {
        sources.push(ContactSource {
            id: "mailcraft:not-configured".into(),
            provider: "mailcraft".into(),
            label: "Mailcraft — export required".into(),
            path: String::new(),
            kind: "mailcraft-export".into(),
            importable: false,
            detail: "Mailcraft is installed. Export contacts as vCard or Outlook CSV, then import the file here.".into(),
        });
    }
    sources
}

fn contacts_source_file() -> Result<PathBuf, String> {
    let file = config_file()?;
    Ok(file.with_file_name("contacts-source.json"))
}

#[tauri::command]
fn contacts_detect_sources() -> Result<Vec<ContactSource>, String> {
    Ok(detected_contact_sources())
}

#[tauri::command]
fn contacts_get_source() -> Result<Option<ContactSource>, String> {
    let file = contacts_source_file()?;
    if !file.is_file() {
        return Ok(None);
    }
    serde_json::from_slice(&std::fs::read(file).map_err(|e| format!("read contact source: {e}"))?)
        .map(Some)
        .map_err(|e| format!("parse contact source: {e}"))
}

#[tauri::command]
fn contacts_set_source(source: ContactSource) -> Result<(), String> {
    let file = contacts_source_file()?;
    std::fs::create_dir_all(file.parent().ok_or("bad config path")?)
        .map_err(|e| format!("create contacts config dir: {e}"))?;
    std::fs::write(
        file,
        serde_json::to_vec_pretty(&source).map_err(|e| format!("serialize contact source: {e}"))?,
    )
    .map_err(|e| format!("write contact source: {e}"))
}

fn selected_local_file(path: &str, dir: &str) -> Result<PathBuf, String> {
    let root = std::fs::canonicalize(&dir).map_err(|e| format!("music folder: {e}"))?;
    let file = std::fs::canonicalize(&path).map_err(|e| format!("audio file: {e}"))?;
    if !file.starts_with(&root) || !file.is_file() {
        return Err("audio file is outside the selected music folder".into());
    }
    Ok(file)
}

const PHOTO_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "heic", "heif", "webp", "gif", "mov", "mp4",
];
const AUDIO_EXTENSIONS: &[&str] = &["mp3", "m4a", "mp4"];

#[derive(Clone, serde::Serialize)]
struct PhotoRecord {
    id: String,
    path: String,
    relative: String,
    name: String,
    size: u64,
}

#[derive(Clone, serde::Serialize)]
struct PhotoAlbum {
    id: i64,
    title: String,
    uuid: String,
    count: usize,
    photo_ids: Vec<String>,
}

fn is_photo_path(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| PHOTO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn is_audio_path(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| AUDIO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn count_local_files(
    root: &std::path::Path,
    predicate: fn(&std::path::Path) -> bool,
) -> Result<usize, String> {
    let mut count = 0;
    for entry in std::fs::read_dir(root).map_err(|e| format!("read media folder: {e}"))? {
        let entry = entry.map_err(|e| format!("read media entry: {e}"))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|e| format!("inspect media entry: {e}"))?;
        if file_type.is_dir() {
            count += count_local_files(&path, predicate)?;
        } else if file_type.is_file() && predicate(&path) {
            count += 1;
        }
    }
    Ok(count)
}

fn count_local_files_if_configured(
    dir: Option<&str>,
    predicate: fn(&std::path::Path) -> bool,
) -> Option<usize> {
    let dir = dir.filter(|value| !value.trim().is_empty())?;
    count_local_files(std::path::Path::new(dir), predicate).ok()
}

fn collect_local_photo_files(
    root: &std::path::Path,
    dir: &std::path::Path,
    out: &mut Vec<PhotoRecord>,
) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("read photo folder: {e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("read photo entry: {e}"))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|e| format!("inspect photo entry: {e}"))?;
        if file_type.is_dir() {
            collect_local_photo_files(root, &path, out)?;
        } else if file_type.is_file() && is_photo_path(&path) {
            let metadata = entry
                .metadata()
                .map_err(|e| format!("read photo metadata: {e}"))?;
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            let path_string = path.to_string_lossy().into_owned();
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_string();
            out.push(PhotoRecord {
                id: path_string.clone(),
                path: path_string,
                relative,
                name,
                size: metadata.len(),
            });
        }
    }
    Ok(())
}

fn selected_photo_file(path: &str, dir: &str) -> Result<PathBuf, String> {
    let root = std::fs::canonicalize(dir).map_err(|e| format!("photo folder: {e}"))?;
    let file = std::fs::canonicalize(path).map_err(|e| format!("photo file: {e}"))?;
    if !file.starts_with(&root) || !file.is_file() || !is_photo_path(&file) {
        return Err("photo file is outside the selected photo folder".into());
    }
    Ok(file)
}

#[tauri::command]
async fn prepare_audio(path: String, dir: String, app: tauri::AppHandle) -> Result<String, String> {
    run_blocking(move || {
        use tauri::Manager;

        let file = selected_local_file(&path, &dir)?;
        app.asset_protocol_scope()
            .allow_file(&file)
            .map_err(|e| format!("allow audio file: {e}"))?;
        Ok(file.to_string_lossy().into_owned())
    })
    .await
}

#[tauri::command]
async fn read_audio(path: String, dir: String) -> Result<Vec<u8>, String> {
    run_blocking(move || {
        let file = selected_local_file(&path, &dir)?;
        std::fs::read(&file).map_err(|e| format!("read audio file: {e}"))
    })
    .await
}

#[derive(serde::Serialize)]
struct PhoneAudio {
    path: String,
    mime_type: String,
}

fn audio_mime_type(path: &std::path::Path) -> String {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "mp3" => "audio/mpeg",
        "m4a" | "mp4" => "audio/mp4",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "aac" => "audio/aac",
        "ogg" | "opus" => "audio/ogg",
        _ => "application/octet-stream",
    }
    .to_string()
}

#[tauri::command]
async fn phone_audio(pid: String, app: tauri::AppHandle) -> Result<PhoneAudio, String> {
    run_blocking(move || {
        use tauri::Manager;

        let pid = pid.trim().to_string();
        pid.parse::<i64>()
            .map_err(|_| format!("invalid phone track id: {pid}"))?;
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| format!("clock error: {e}"))?
            .as_nanos();
        let out_dir = std::env::temp_dir().join(format!(
            "iphonemagic-phone-audio-{}-{pid}-{nonce}",
            std::process::id()
        ));

        let result = (|| {
            std::fs::create_dir(&out_dir).map_err(|e| format!("create phone audio cache: {e}"))?;
            let out_arg = out_dir.to_string_lossy().into_owned();
            run_cli(&["export", "--pids", &pid, "--out", &out_arg])?;
            let file = std::fs::read_dir(&out_dir)
                .map_err(|e| format!("read phone audio cache: {e}"))?
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .find(|path| path.is_file())
                .ok_or_else(|| "This song has no downloadable audio on the phone.".to_string())?;
            app.asset_protocol_scope()
                .allow_file(&file)
                .map_err(|e| format!("allow phone audio file: {e}"))?;
            Ok(PhoneAudio {
                path: file.to_string_lossy().into_owned(),
                mime_type: audio_mime_type(&file),
            })
        })();
        if result.is_err() {
            let _ = std::fs::remove_dir_all(&out_dir);
        }
        result
    })
    .await
}

#[tauri::command]
async fn phone_audio_cleanup(path: String) -> Result<(), String> {
    run_blocking(move || {
        let file = validate_phone_audio_file(&path)?;
        let parent = file
            .parent()
            .ok_or_else(|| "invalid phone audio cache path".to_string())?;
        std::fs::remove_dir_all(parent).map_err(|e| format!("remove phone audio cache: {e}"))
    })
    .await
}

fn validate_phone_audio_file(path: &str) -> Result<PathBuf, String> {
    let file = PathBuf::from(path);
    let parent = file
        .parent()
        .ok_or_else(|| "invalid phone audio cache path".to_string())?;
    if !parent.exists() {
        return Err("phone audio cache is no longer available".into());
    }
    let parent_name = parent
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "invalid phone audio cache directory".to_string())?;
    let prefix = format!("iphonemagic-phone-audio-{}-", std::process::id());
    let temp_root = std::env::temp_dir()
        .canonicalize()
        .map_err(|e| format!("phone audio temp directory: {e}"))?;
    let parent = parent
        .canonicalize()
        .map_err(|e| format!("phone audio cache directory: {e}"))?;
    if parent.parent() != Some(temp_root.as_path()) || !parent_name.starts_with(&prefix) {
        return Err("refusing to access an unrelated phone audio path".into());
    }
    let file = file
        .canonicalize()
        .map_err(|e| format!("phone audio file: {e}"))?;
    if !file.is_file() || file.parent() != Some(parent.as_path()) {
        return Err("phone audio file is not available".into());
    }
    Ok(file)
}

#[tauri::command]
async fn phone_audio_bytes(path: String) -> Result<Vec<u8>, String> {
    run_blocking(move || {
        let file = validate_phone_audio_file(&path)?;
        std::fs::read(file).map_err(|e| format!("read phone audio: {e}"))
    })
    .await
}

#[derive(serde::Serialize)]
struct ArtworkPreview {
    path: String,
    mime_type: String,
    // The data URL keeps previews reliable in WebKit even when asset-scope
    // permissions are still being refreshed after a cache invalidation or refresh.
    #[serde(rename = "dataUrl")]
    data_url: String,
}

fn image_mime_type(path: &std::path::Path) -> String {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "bmp" => "image/bmp",
        "webp" => "image/webp",
        "tif" | "tiff" => "image/tiff",
        _ => "application/octet-stream",
    }
    .to_string()
}

fn cache_file_in_dir(dir: &std::path::Path, kind: &str) -> Result<PathBuf, String> {
    std::fs::read_dir(dir)
        .map_err(|e| format!("read {kind} cache: {e}"))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.is_file())
        .ok_or_else(|| format!("the media file has no embedded artwork"))
}

fn artwork_cache_root() -> Result<PathBuf, String> {
    let root = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .ok_or_else(|| "cannot determine the artwork cache directory".to_string())?
        .join("iphonemagic")
        .join("artwork");
    std::fs::create_dir_all(&root).map_err(|e| format!("create artwork cache root: {e}"))?;
    Ok(root)
}

fn artwork_cache_key(value: &str) -> String {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn local_artwork_cache_dir(file: &std::path::Path) -> Result<PathBuf, String> {
    let metadata = std::fs::metadata(file).map_err(|e| format!("read media metadata: {e}"))?;
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let key = format!("{}:{}:{}", file.to_string_lossy(), metadata.len(), modified);
    Ok(artwork_cache_root()?
        .join("local")
        .join(artwork_cache_key(&key)))
}

fn phone_artwork_cache_dir(relative_path: &str) -> Result<PathBuf, String> {
    Ok(artwork_cache_root()?
        .join("phone")
        .join(artwork_cache_key(relative_path)))
}

fn allow_artwork_preview(
    app: &tauri::AppHandle,
    preview: &std::path::Path,
) -> Result<ArtworkPreview, String> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use tauri::Manager;

    app.asset_protocol_scope()
        .allow_file(preview)
        .map_err(|e| format!("allow artwork file: {e}"))?;
    let mime_type = image_mime_type(preview);
    let bytes = std::fs::read(preview).map_err(|e| format!("read artwork preview: {e}"))?;
    Ok(ArtworkPreview {
        data_url: format!("data:{mime_type};base64,{}", STANDARD.encode(bytes)),
        mime_type,
        path: preview.to_string_lossy().into_owned(),
    })
}

#[tauri::command]
async fn local_artwork(
    path: String,
    dir: String,
    force_refresh: bool,
    app: tauri::AppHandle,
) -> Result<ArtworkPreview, String> {
    run_blocking(move || {
        let file = selected_local_file(&path, &dir)?;
        let out_dir = local_artwork_cache_dir(&file)?;
        if force_refresh {
            let _ = std::fs::remove_dir_all(&out_dir);
        }
        let result = (|| {
            if let Ok(preview) = cache_file_in_dir(&out_dir, "artwork") {
                return allow_artwork_preview(&app, &preview);
            }
            std::fs::create_dir_all(&out_dir).map_err(|e| format!("create artwork cache: {e}"))?;
            let out_arg = out_dir.to_string_lossy().into_owned();
            let file_arg = file.to_string_lossy().into_owned();
            run_cli_unlocked(&["artwork-extract", &file_arg, "--out", &out_arg])?;
            let preview = cache_file_in_dir(&out_dir, "artwork")?;
            allow_artwork_preview(&app, &preview)
        })();
        result
    })
    .await
}

#[tauri::command]
async fn phone_artwork(
    path: String,
    force_refresh: bool,
    app: tauri::AppHandle,
) -> Result<ArtworkPreview, String> {
    run_blocking(move || {
        let out_dir = phone_artwork_cache_dir(&path)?;
        if force_refresh {
            let _ = std::fs::remove_dir_all(&out_dir);
        }
        let result = (|| {
            if let Ok(preview) = cache_file_in_dir(&out_dir, "phone artwork") {
                return allow_artwork_preview(&app, &preview);
            }
            std::fs::create_dir_all(&out_dir)
                .map_err(|e| format!("create phone artwork cache: {e}"))?;
            let out_arg = out_dir.to_string_lossy().into_owned();
            run_cli(&["artwork-export", "--path", &path, "--out", &out_arg])?;
            let preview = cache_file_in_dir(&out_dir, "phone artwork")?;
            allow_artwork_preview(&app, &preview)
        })();
        result
    })
    .await
}

#[tauri::command]
async fn trash_local(path: String, dir: String) -> Result<String, String> {
    run_blocking(move || {
        let file = selected_local_file(&path, &dir)?;
        let out = Command::new("gio")
            .args(["trash", file.to_string_lossy().as_ref()])
            .output()
            .map_err(|e| format!("move to Trash: {e}"))?;
        if !out.status.success() {
            let reason = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if reason.is_empty() {
                "move to Trash failed".into()
            } else {
                format!("move to Trash failed: {reason}")
            });
        }
        Ok(file.to_string_lossy().into_owned())
    })
    .await
}

#[tauri::command]
async fn trash_local_photos(paths: Vec<String>, dir: String) -> Result<String, String> {
    run_blocking(move || {
        if paths.is_empty() {
            return Err("select at least one local photo first".into());
        }
        let root = std::fs::canonicalize(&dir).map_err(|e| format!("photo folder: {e}"))?;
        let mut files = Vec::new();
        for path in paths {
            let file = std::fs::canonicalize(&path).map_err(|e| format!("photo file: {e}"))?;
            if !file.starts_with(&root) || !file.is_file() {
                return Err("a selected photo is outside the configured photo folder".into());
            }
            if !files.iter().any(|existing: &PathBuf| existing == &file) {
                files.push(file);
            }
        }

        let mut command = Command::new("gio");
        command.arg("trash");
        for file in &files {
            command.arg(file);
        }
        let output = command
            .output()
            .map_err(|e| format!("move photos to Trash: {e}"))?;
        if !output.status.success() {
            let reason = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(if reason.is_empty() {
                "move photos to Trash failed".into()
            } else {
                format!("move photos to Trash failed: {reason}")
            });
        }
        Ok(format!(
            "Moved {} photo(s) to the system Trash.",
            files.len()
        ))
    })
    .await
}

#[tauri::command]
async fn music_list_tsv() -> Result<String, String> {
    run_cli_async(vec!["list".into(), "--tsv".into()]).await
}

#[tauri::command]
async fn local_list(dir: String) -> Result<String, String> {
    run_cli_async(vec!["local".into(), "--artwork".into(), "--".into(), dir]).await
}

#[tauri::command]
async fn overview_counts(
    music_dir: Option<String>,
    photos_dir: Option<String>,
    contacts_dir: Option<String>,
    include_phone: bool,
) -> Result<OverviewCounts, String> {
    run_blocking(move || {
        let local_music = count_local_files_if_configured(music_dir.as_deref(), is_audio_path);
        let local_photos = count_local_files_if_configured(photos_dir.as_deref(), is_photo_path);
        let local_contacts = contacts_dir
            .as_deref()
            .filter(|dir| !dir.trim().is_empty())
            .and_then(|dir| read_contacts_json(std::path::Path::new(dir)).ok())
            .map(|contacts| contacts.len());

        let (phone_music, phone_photos, phone_contacts) = if include_phone {
            let phone_music = run_cli(&["list", "--tsv"]).ok().map(|text| {
                stdout_only(&text)
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .count()
            });
            let phone_photos = run_cli(&["photos", "--list"])
                .ok()
                .map(|text| parse_phone_photo_list(&text).len());

            let mut args = vec!["contacts-list".to_string()];
            if let Some(dir) = contacts_dir.as_deref().filter(|dir| !dir.trim().is_empty()) {
                args.extend(["--state-dir".to_string(), dir.to_string()]);
            }
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let phone_contacts = run_cli(&refs)
                .ok()
                .and_then(|text| parse_phone_contacts_json(&text).ok())
                .and_then(|contacts| contacts.as_array().map(Vec::len));

            (phone_music, phone_photos, phone_contacts)
        } else {
            (None, None, None)
        };

        Ok(OverviewCounts {
            local_music,
            phone_music,
            local_photos,
            phone_photos,
            local_contacts,
            phone_contacts,
        })
    })
    .await
}

#[tauri::command]
async fn export_pids(pids: Vec<String>, out_dir: String) -> Result<String, String> {
    run_cli_async(vec![
        "export".into(),
        "--pids".into(),
        pids.join(","),
        "--out".into(),
        out_dir,
    ])
    .await
}

#[tauri::command]
async fn remove_pids(app: tauri::AppHandle, pids: Vec<String>) -> Result<String, String> {
    run_blocking(move || remove_pids_blocking(app, pids)).await
}

fn remove_pids_blocking(app: tauri::AppHandle, pids: Vec<String>) -> Result<String, String> {
    use std::io::{BufRead, Read};
    use tauri::Emitter;

    let _device_guard = device_cli_lock()
        .lock()
        .map_err(|_| "device operation lock was poisoned".to_string())?;
    let bin = cli_path()?;
    let mut child = Command::new(&bin)
        .args(["remove", "--pids", &pids.join(","), "--yes"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to run {}: {e}", bin.display()))?;
    let mut stdout = std::io::BufReader::new(child.stdout.take().expect("piped stdout"));
    let mut stderr = child.stderr.take().expect("piped stderr");
    let waiter = std::thread::spawn(move || {
        let mut err = String::new();
        let _ = stderr.read_to_string(&mut err);
        err
    });

    let mut text = String::new();
    let mut line = String::new();
    loop {
        line.clear();
        if stdout.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let l = line.trim_end_matches(['\r', '\n']);
        if let Some(rest) = l.strip_prefix("REMOVE_PROGRESS\t") {
            let mut it = rest.splitn(3, '\t');
            if let (Some(done), Some(total), Some(file)) = (
                it.next().and_then(|v| v.parse::<u32>().ok()),
                it.next().and_then(|v| v.parse::<u32>().ok()),
                it.next(),
            ) {
                let _ = app.emit(
                    "remove-progress",
                    RemoveProgress {
                        done,
                        total,
                        file: file.to_string(),
                    },
                );
            }
            continue;
        }
        if l.starts_with("match: ") {
            continue;
        }
        text.push_str(l);
        text.push('\n');
    }
    let err = waiter.join().unwrap_or_default();
    let status = child.wait().map_err(|e| format!("wait for CLI: {e}"))?;
    if !err.is_empty() {
        text.push_str("\n[stderr]\n");
        text.push_str(&err);
    }
    if !status.success() {
        return Err(text.trim().to_string());
    }
    Ok(text)
}

#[tauri::command]
async fn playlist_pids(name: String, pids: Vec<String>) -> Result<String, String> {
    run_cli_async(vec![
        "playlist".into(),
        name,
        "--pids".into(),
        pids.join(","),
    ])
    .await
}

#[tauri::command]
async fn playlists_list() -> Result<String, String> {
    run_cli_async(vec!["playlists".into()]).await
}

#[tauri::command]
async fn playlist_create(name: String) -> Result<String, String> {
    run_cli_async(vec!["playlist".into(), name]).await
}

#[tauri::command]
async fn playlist_rename(old_name: String, new_name: String) -> Result<String, String> {
    run_cli_async(vec![
        "playlist".into(),
        old_name,
        "--rename".into(),
        new_name,
    ])
    .await
}

#[tauri::command]
async fn playlist_remove_pids(name: String, pids: Vec<String>) -> Result<String, String> {
    run_cli_async(vec![
        "playlist".into(),
        name,
        "--remove-pids".into(),
        pids.join(","),
    ])
    .await
}

#[tauri::command]
async fn playlist_delete(name: String) -> Result<String, String> {
    run_cli_async(vec!["playlist".into(), name, "--delete".into()]).await
}

#[tauri::command]
async fn sync_preview(dir: String) -> Result<String, String> {
    run_cli_async(vec!["sync".into(), "--dry-run".into(), "--".into(), dir]).await
}

#[tauri::command]
async fn sync_now(dir: String) -> Result<String, String> {
    run_cli_async(vec!["sync".into(), "--".into(), dir]).await
}

#[derive(Clone, serde::Serialize)]
struct AddProgress {
    done: u32,
    total: u32,
    file: String,
}

#[derive(Clone, serde::Serialize)]
struct RemoveProgress {
    done: u32,
    total: u32,
    file: String,
}

#[derive(Clone, serde::Serialize)]
struct ArtworkProgress {
    done: u32,
    total: u32,
    file: String,
    state: String,
}

#[derive(Clone, serde::Serialize)]
struct PhotoSyncProgress {
    direction: String,
    done: u32,
    total: u32,
    file: String,
    state: String,
}

// Streams the CLI's upload loop: `PROGRESS\t<done>\t<total>\t<file>` lines are
// turned into `add-progress` events for the GUI progress bar; everything else
// is collected into the returned output like run_cli would.
#[tauri::command]
async fn add_music(
    app: tauri::AppHandle,
    files: Vec<String>,
    playlist: Option<String>,
) -> Result<String, String> {
    run_blocking(move || add_music_blocking(app, files, playlist)).await
}

fn add_music_blocking(
    app: tauri::AppHandle,
    files: Vec<String>,
    playlist: Option<String>,
) -> Result<String, String> {
    use std::io::{BufRead, Read};
    use tauri::Emitter;

    let _device_guard = device_cli_lock()
        .lock()
        .map_err(|_| "device operation lock was poisoned".to_string())?;
    let bin = cli_path()?;
    let mut args: Vec<String> = vec!["add".into()];
    if let Some(name) = playlist {
        if !name.trim().is_empty() {
            args.push("--playlist".into());
            args.push(name);
        }
    }
    args.push("--".into());
    args.extend(files);

    let mut child = std::process::Command::new(&bin)
        .args(&args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to run {}: {e}", bin.display()))?;
    let mut stdout = std::io::BufReader::new(child.stdout.take().expect("piped stdout"));
    let mut stderr = child.stderr.take().expect("piped stderr");
    // Drain stderr on its own thread so the child can never block on a full pipe.
    let waiter = std::thread::spawn(move || {
        let mut err = String::new();
        let _ = stderr.read_to_string(&mut err);
        err
    });

    let mut text = String::new();
    let mut line = String::new();
    loop {
        line.clear();
        if stdout.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let l = line.trim_end_matches(['\r', '\n']);
        if let Some(rest) = l.strip_prefix("PROGRESS\t") {
            let mut it = rest.splitn(3, '\t');
            if let (Some(done), Some(total)) = (
                it.next().and_then(|v| v.parse::<u32>().ok()),
                it.next().and_then(|v| v.parse::<u32>().ok()),
            ) {
                let file = it.next().unwrap_or("").to_string();
                let _ = app.emit("add-progress", AddProgress { done, total, file });
            }
            continue;
        }
        text.push_str(l);
        text.push('\n');
    }
    let err = waiter.join().unwrap_or_default();
    let status = child.wait().map_err(|e| format!("wait for CLI: {e}"))?;
    if !err.is_empty() {
        text.push_str("\n[stderr]\n");
        text.push_str(&err);
    }
    if !status.success() {
        return Err(text.trim().to_string());
    }
    Ok(text)
}

// Streams artwork preparation progress so the GUI can show both the current
// file and the completed/queued state of every file being repaired.
#[tauri::command]
async fn artwork_repair(app: tauri::AppHandle, dir: String) -> Result<String, String> {
    run_blocking(move || artwork_repair_blocking(app, dir)).await
}

fn artwork_repair_blocking(app: tauri::AppHandle, dir: String) -> Result<String, String> {
    use std::io::{BufRead, Read};
    use tauri::Emitter;

    let bin = cli_path()?;
    let mut child = Command::new(&bin)
        .args(["artwork", "--apply", "--", &dir])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to run {}: {e}", bin.display()))?;
    let mut stdout = std::io::BufReader::new(child.stdout.take().expect("piped stdout"));
    let mut stderr = child.stderr.take().expect("piped stderr");
    let waiter = std::thread::spawn(move || {
        let mut err = String::new();
        let _ = stderr.read_to_string(&mut err);
        err
    });

    let mut text = String::new();
    let mut line = String::new();
    loop {
        line.clear();
        if stdout.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let l = line.trim_end_matches(['\r', '\n']);
        if let Some(rest) = l.strip_prefix("ARTWORK_PROGRESS\t") {
            let mut it = rest.splitn(4, '\t');
            if let (Some(done), Some(total), Some(state), Some(file)) = (
                it.next().and_then(|v| v.parse::<u32>().ok()),
                it.next().and_then(|v| v.parse::<u32>().ok()),
                it.next(),
                it.next(),
            ) {
                let _ = app.emit(
                    "artwork-progress",
                    ArtworkProgress {
                        done,
                        total,
                        file: file.to_string(),
                        state: state.to_string(),
                    },
                );
            }
            continue;
        }
        text.push_str(l);
        text.push('\n');
    }
    let err = waiter.join().unwrap_or_default();
    let status = child.wait().map_err(|e| format!("wait for CLI: {e}"))?;
    if !err.is_empty() {
        text.push_str("\n[stderr]\n");
        text.push_str(&err);
    }
    if !status.success() {
        return Err(text.trim().to_string());
    }
    Ok(text)
}

#[tauri::command]
async fn photos_list() -> Result<String, String> {
    run_cli_async(vec!["photos".into(), "--list".into()]).await
}

fn parse_phone_photo_list(text: &str) -> Vec<PhotoRecord> {
    stdout_only(text)
        .lines()
        .filter_map(|line| {
            let (size, path) = line.trim().split_once("KiB")?;
            let path = path.trim();
            if !path.starts_with("/DCIM/") {
                return None;
            }
            let name = path.rsplit('/').next().unwrap_or(path).to_string();
            let relative = path.strip_prefix("/DCIM/").unwrap_or(path).to_string();
            Some(PhotoRecord {
                id: path.to_string(),
                path: path.to_string(),
                relative,
                name,
                size: size.trim().parse::<u64>().unwrap_or(0) * 1024,
            })
        })
        .collect()
}

fn stdout_only(text: &str) -> &str {
    text.split("\n[stderr]\n").next().unwrap_or(text)
}

#[tauri::command]
async fn photos_phone_list() -> Result<Vec<PhotoRecord>, String> {
    run_blocking(move || {
        let output = run_cli(&["photos", "--list"])?;
        Ok(parse_phone_photo_list(&output))
    })
    .await
}

fn parse_photo_albums(text: &str) -> Vec<PhotoAlbum> {
    let mut albums = Vec::new();
    let mut members = Vec::<(i64, String)>::new();
    for line in stdout_only(text).lines() {
        let mut fields = line.split('\t');
        match fields.next() {
            Some("ALBUM") => {
                let id = fields.next().and_then(|value| value.parse().ok());
                let title = fields.next().map(str::to_string);
                let uuid = fields.next().map(str::to_string);
                let count = fields.next().and_then(|value| value.parse().ok());
                if let (Some(id), Some(title), Some(uuid), Some(count)) = (id, title, uuid, count) {
                    albums.push(PhotoAlbum {
                        id,
                        title,
                        uuid,
                        count,
                        photo_ids: Vec::new(),
                    });
                }
            }
            Some("MEMBER") => {
                let id = fields.next().and_then(|value| value.parse().ok());
                let path = fields.next().map(str::to_string);
                if let (Some(id), Some(path)) = (id, path) {
                    members.push((id, path));
                }
            }
            _ => {}
        }
    }
    for (id, path) in members {
        if let Some(album) = albums.iter_mut().find(|album| album.id == id) {
            album.photo_ids.push(path);
        }
    }
    albums
}

#[tauri::command]
async fn photos_albums() -> Result<Vec<PhotoAlbum>, String> {
    run_blocking(move || {
        let output = run_cli(&["photos", "--albums"])?;
        Ok(parse_photo_albums(&output))
    })
    .await
}

#[tauri::command]
async fn photos_album_create(title: String) -> Result<String, String> {
    run_cli_async(vec!["photos".into(), "--album-create".into(), title]).await
}

#[tauri::command]
async fn photos_album_delete(id: i64) -> Result<String, String> {
    run_cli_async(vec![
        "photos".into(),
        "--album-delete".into(),
        id.to_string(),
    ])
    .await
}

async fn photos_album_membership(id: i64, files: Vec<String>, add: bool) -> Result<String, String> {
    let mut args = vec![
        "photos".into(),
        if add { "--album-add" } else { "--album-remove" }.into(),
        id.to_string(),
    ];
    for file in files {
        args.push("--file".into());
        args.push(file);
    }
    run_cli_async(args).await
}

#[tauri::command]
async fn photos_album_add(id: i64, files: Vec<String>) -> Result<String, String> {
    photos_album_membership(id, files, true).await
}

#[tauri::command]
async fn photos_album_remove(id: i64, files: Vec<String>) -> Result<String, String> {
    photos_album_membership(id, files, false).await
}

#[tauri::command]
async fn photos_local_list(dir: String) -> Result<Vec<PhotoRecord>, String> {
    run_blocking(move || {
        let root = std::fs::canonicalize(&dir).map_err(|e| format!("photo folder: {e}"))?;
        if !root.is_dir() {
            return Err("selected photo folder is not a directory".into());
        }
        let mut photos = Vec::new();
        collect_local_photo_files(&root, &root, &mut photos)?;
        photos.sort_by_cached_key(|photo| photo.relative.to_ascii_lowercase());
        Ok(photos)
    })
    .await
}

#[tauri::command]
async fn photos_local_source(
    path: String,
    dir: String,
    app: tauri::AppHandle,
) -> Result<String, String> {
    run_blocking(move || {
        use tauri::Manager;

        let file = selected_photo_file(&path, &dir)?;
        app.asset_protocol_scope()
            .allow_file(&file)
            .map_err(|e| format!("allow local photo: {e}"))?;
        Ok(file.to_string_lossy().into_owned())
    })
    .await
}

#[tauri::command]
async fn photos_phone_cache(
    app: tauri::AppHandle,
    paths: Vec<String>,
    reset: bool,
) -> Result<String, String> {
    run_blocking(move || {
        use tauri::Manager;

        let dir =
            std::env::temp_dir().join(format!("iphonemagic-photo-cache-{}", std::process::id()));
        if reset && dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| format!("clear photo cache: {e}"))?;
        }
        std::fs::create_dir_all(&dir).map_err(|e| format!("create photo cache: {e}"))?;
        let out = dir.to_string_lossy().into_owned();
        let mut args = vec!["photos".to_string(), "--out".to_string(), out.clone()];
        for path in paths {
            args.push("--file".into());
            args.push(path);
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        if let Err(error) = run_cli(&refs) {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(error);
        }
        let root = std::fs::canonicalize(&dir).map_err(|e| format!("photo cache: {e}"))?;
        let mut files = Vec::new();
        collect_local_photo_files(&root, &root, &mut files)?;
        for photo in files {
            app.asset_protocol_scope()
                .allow_file(PathBuf::from(photo.path))
                .map_err(|e| format!("allow phone photo: {e}"))?;
        }
        Ok(root.to_string_lossy().into_owned())
    })
    .await
}

#[tauri::command]
async fn photos_pull(dir: String) -> Result<String, String> {
    run_cli_async(vec!["photos".into(), "--out".into(), dir]).await
}

fn photos_progress_blocking(
    app: tauri::AppHandle,
    args: Vec<String>,
    direction: &str,
) -> Result<String, String> {
    use std::io::{BufRead, Read};
    use tauri::Emitter;

    let bin = cli_path()?;
    let mut child = Command::new(&bin)
        .args(&args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to run {}: {e}", bin.display()))?;
    let mut stdout = std::io::BufReader::new(child.stdout.take().expect("piped stdout"));
    let mut stderr = child.stderr.take().expect("piped stderr");
    let waiter = std::thread::spawn(move || {
        let mut err = String::new();
        let _ = stderr.read_to_string(&mut err);
        err
    });

    let mut text = String::new();
    let mut line = String::new();
    loop {
        line.clear();
        if stdout.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let value = line.trim_end_matches(['\r', '\n']);
        if let Some(rest) = value.strip_prefix("PHOTO_PROGRESS\t") {
            let mut parts = rest.splitn(4, '\t');
            if let (Some(done), Some(total), Some(state), Some(file)) = (
                parts.next().and_then(|value| value.parse::<u32>().ok()),
                parts.next().and_then(|value| value.parse::<u32>().ok()),
                parts.next(),
                parts.next(),
            ) {
                let _ = app.emit(
                    "photo-sync-progress",
                    PhotoSyncProgress {
                        direction: direction.to_string(),
                        done,
                        total,
                        file: file.to_string(),
                        state: state.to_string(),
                    },
                );
            }
            continue;
        }
        text.push_str(value);
        text.push('\n');
    }
    let err = waiter.join().unwrap_or_default();
    let status = child
        .wait()
        .map_err(|e| format!("wait for photo sync: {e}"))?;
    if !err.is_empty() {
        text.push_str("\n[stderr]\n");
        text.push_str(&err);
    }
    if !status.success() {
        return Err(text.trim().to_string());
    }
    Ok(text)
}

#[tauri::command]
async fn photos_pull_progress(
    app: tauri::AppHandle,
    dir: String,
    files: Vec<String>,
) -> Result<String, String> {
    run_blocking(move || {
        let mut args = vec![
            "photos".into(),
            "--skip-existing".into(),
            "--progress".into(),
            "--out".into(),
            dir,
        ];
        for file in files {
            args.push("--file".into());
            args.push(file);
        }
        photos_progress_blocking(app, args, "to-computer")
    })
    .await
}

#[tauri::command]
async fn photos_push_progress(
    app: tauri::AppHandle,
    dir: String,
    files: Vec<String>,
) -> Result<String, String> {
    run_blocking(move || {
        let mut args = vec!["photos".into(), "--push".into(), dir, "--progress".into()];
        for file in files {
            args.push("--file".into());
            args.push(file);
        }
        photos_progress_blocking(app, args, "to-phone")
    })
    .await
}

#[tauri::command]
async fn photos_pull_skip_existing(dir: String) -> Result<String, String> {
    run_cli_async(vec![
        "photos".into(),
        "--skip-existing".into(),
        "--out".into(),
        dir,
    ])
    .await
}

#[tauri::command]
async fn photos_push(dir: String) -> Result<String, String> {
    run_cli_async(vec!["photos".into(), "--push".into(), dir]).await
}

#[tauri::command]
async fn contacts_backup(dir: String) -> Result<String, String> {
    run_cli_async(vec!["contacts".into(), "--out".into(), dir]).await
}

fn parse_phone_contacts_json(text: &str) -> Result<serde_json::Value, String> {
    let payload = stdout_only(text).trim();
    if payload.is_empty() {
        return Err("phone contact sync did not return contact data".into());
    }
    let contacts: serde_json::Value =
        serde_json::from_str(payload).map_err(|e| format!("parse phone contacts: {e}"))?;
    if !contacts.is_array() {
        return Err("phone contact sync returned an invalid contact list".into());
    }
    Ok(contacts)
}

fn parse_contact_device_source(text: &str) -> Result<serde_json::Value, String> {
    let payload = stdout_only(text).trim();
    if payload.is_empty() {
        return Err("phone contact source query did not return data".into());
    }
    let source: serde_json::Value =
        serde_json::from_str(payload).map_err(|e| format!("parse phone contact source: {e}"))?;
    if !source.is_object()
        || source
            .get("source")
            .and_then(|value| value.as_str())
            .is_none()
    {
        return Err("phone contact source query returned an invalid result".into());
    }
    Ok(source)
}

fn friendly_contacts_error(error: &str) -> String {
    let lower = error.to_ascii_lowercase();
    if lower.contains("insufficient free disk space")
        || lower.contains("mberrordomain/105")
        || lower.contains("errorcode 105")
    {
        return "There is not enough free space to read the iPhone contacts. Free space on the home drive, then try again.".into();
    }
    if lower.contains("timed out") {
        return "Reading the iPhone contacts timed out. Keep the phone unlocked and connected, then try again.".into();
    }
    if lower.contains("unexpected-eof")
        || lower.contains("unexpected eof")
        || lower.contains("device socket")
        || lower.contains("close_notify")
    {
        return "The iPhone connection closed while reading contacts. Unlock the iPhone, keep it connected, and try again.".into();
    }
    if lower.contains("passcode")
        || lower.contains("trust")
        || lower.contains("backup failed (208)")
    {
        return "iOS requires the iPhone to be unlocked and trusted for live contact sync. Enter the device passcode on the iPhone itself, then try again.".into();
    }
    if lower.contains("addressbook.sqlitedb not found") {
        return "The backup completed but did not contain the iPhone address book. Keep the phone unlocked and try the contact refresh again.".into();
    }
    let _ = error;
    if lower.contains("refused to sync") || lower.contains("cancelled the sync") {
        return "The iPhone refused live Contacts sync. Keep it unlocked and connected, then try again. If iCloud Contacts is enabled, iOS may require that account to be temporarily disabled before tethered sync.".into();
    }
    "Could not read contacts from the iPhone over live sync. Keep it unlocked and connected, then try again.".into()
}

fn friendly_contacts_apply_error(error: &str) -> String {
    let lower = error.to_ascii_lowercase();
    if lower.contains("deleting contacts over mobilesync") || lower.contains("nothing was applied")
    {
        return "The active iPhoneMagic CLI rejected a phone-contact deletion. Restart iPhoneMagic so it uses the current CLI build; normal two-way sync does not delete phone contacts, and no changes were applied.".into();
    }
    if lower.contains("timed out") {
        return "Writing contacts to the iPhone timed out. Keep the phone unlocked and connected, then check the phone before trying again.".into();
    }
    if lower.contains("passcode")
        || lower.contains("trust")
        || lower.contains("backup failed (208)")
    {
        return "iOS requires the iPhone to be unlocked and trusted for live contact sync. Enter the device passcode on the iPhone itself, then try again.".into();
    }
    if lower.contains("unexpected-eof")
        || lower.contains("unexpected eof")
        || lower.contains("device socket")
        || lower.contains("close_notify")
    {
        let detail = error.split("\n[stderr]\n").last().unwrap_or(error).trim();
        return format!(
            "The iPhone closed or rejected the contact write session; this does not prove the phone was locked. Keep it awake and connected, then retry after reviewing the write plan. MobileSync detail: {}",
            if detail.is_empty() { "no additional device detail" } else { detail }
        );
    }
    format!("Could not sync contacts to the iPhone: {}", error.trim())
}

static CONTACTS_READ_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

struct ContactsReadGuard;

impl Drop for ContactsReadGuard {
    fn drop(&mut self) {
        CONTACTS_READ_IN_FLIGHT.store(false, Ordering::Release);
    }
}

#[tauri::command]
async fn contacts_list(dir: String) -> Result<serde_json::Value, String> {
    run_blocking(move || {
        if CONTACTS_READ_IN_FLIGHT
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err("A phone contact read is already in progress. Wait for it to finish before trying again.".into());
        }
        let _guard = ContactsReadGuard;
        let result = (|| {
            let mut args = vec!["contacts-list".to_string()];
            if !dir.trim().is_empty() {
                args.extend(["--state-dir".to_string(), dir]);
            }
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let output = run_cli_with_timeout(
                &refs,
                // A first iOS Contacts read can legitimately take several
                // minutes for a few hundred records. Subsequent anchored
                // reads should be much faster, but do not abort the initial
                // snapshot while the phone is still making progress.
                Duration::from_secs(240),
                "phone contact read timed out",
            )?;
            parse_phone_contacts_json(&output)
        })();
        result.map_err(|error| friendly_contacts_error(&error))
    })
    .await
}

#[tauri::command]
async fn contacts_device_source() -> Result<serde_json::Value, String> {
    run_blocking(move || {
        let output = run_cli_with_timeout(
            &["contacts-source"],
            Duration::from_secs(30),
            "phone contact source query timed out",
        )?;
        parse_contact_device_source(&output)
    })
    .await
}

#[tauri::command]
async fn contacts_apply(edits: serde_json::Value, dir: String) -> Result<String, String> {
    run_blocking(move || {
        if !edits.is_object() {
            return Err("contact sync changes must be a JSON object".into());
        }
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| format!("clock error: {e}"))?
            .as_nanos();
        let input = std::env::temp_dir().join(format!(
            "iphonemagic-contact-edits-{}-{nonce}.json",
            std::process::id()
        ));
        let result = (|| {
            std::fs::write(
                &input,
                serde_json::to_vec_pretty(&edits)
                    .map_err(|e| format!("serialize contact sync changes: {e}"))?,
            )
            .map_err(|e| format!("write contact sync changes: {e}"))?;
            let input_arg = input.to_string_lossy().into_owned();
            let mut args = vec!["contacts-apply".to_string(), input_arg];
            if !dir.trim().is_empty() {
                args.extend(["--state-dir".to_string(), dir]);
            }
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            run_cli_with_timeout(
                &refs,
                Duration::from_secs(180),
                "phone contact write timed out",
            )
            .map_err(|error| friendly_contacts_apply_error(&error))
        })();
        let _ = std::fs::remove_file(&input);
        result
    })
    .await
}

#[tauri::command]
async fn contacts_local_list(dir: String) -> Result<serde_json::Value, String> {
    run_blocking(move || {
        let file = std::path::PathBuf::from(dir).join("contacts.json");
        if !file.is_file() {
            return Ok(serde_json::Value::Array(Vec::new()));
        }
        serde_json::from_slice(
            &std::fs::read(file).map_err(|e| format!("read contacts.json: {e}"))?,
        )
        .map_err(|e| format!("parse contacts.json: {e}"))
    })
    .await
}

fn write_contacts_json(root: &std::path::Path, contacts: &serde_json::Value) -> Result<(), String> {
    if !contacts.is_array() {
        return Err("contacts must be an array".into());
    }
    std::fs::create_dir_all(root).map_err(|e| format!("create contacts folder: {e}"))?;
    let temp = root.join("contacts.json.tmp");
    std::fs::write(
        &temp,
        serde_json::to_vec_pretty(contacts).map_err(|e| format!("serialize contacts: {e}"))?,
    )
    .map_err(|e| format!("save contacts: {e}"))?;
    std::fs::rename(&temp, root.join("contacts.json"))
        .map_err(|e| format!("replace contacts.json: {e}"))?;
    Ok(())
}

fn read_contacts_json(root: &std::path::Path) -> Result<Vec<serde_json::Value>, String> {
    let file = root.join("contacts.json");
    if !file.is_file() {
        return Ok(Vec::new());
    }
    let value: serde_json::Value = serde_json::from_slice(
        &std::fs::read(file).map_err(|e| format!("read contacts.json: {e}"))?,
    )
    .map_err(|e| format!("parse contacts.json: {e}"))?;
    value
        .as_array()
        .cloned()
        .ok_or_else(|| "contacts.json must contain an array".into())
}

#[tauri::command]
async fn contacts_save(dir: String, contacts: serde_json::Value) -> Result<String, String> {
    run_blocking(move || {
        let root = std::path::PathBuf::from(&dir);
        write_contacts_json(&root, &contacts)?;
        Ok(format!("saved contacts.json in {}", root.display()))
    })
    .await
}

#[tauri::command]
async fn contacts_save_one(dir: String, contact: serde_json::Value) -> Result<String, String> {
    run_blocking(move || {
        let id = contact
            .get("id")
            .and_then(serde_json::Value::as_i64)
            .ok_or_else(|| "contact must have a numeric id".to_string())?;
        let root = std::path::PathBuf::from(&dir);
        let mut contacts = read_contacts_json(&root)?;
        if let Some(existing) = contacts
            .iter_mut()
            .find(|candidate| candidate.get("id").and_then(serde_json::Value::as_i64) == Some(id))
        {
            *existing = contact;
        } else {
            contacts.push(contact);
        }
        write_contacts_json(&root, &serde_json::Value::Array(contacts))?;
        Ok(format!("saved contact {id} in {}", root.display()))
    })
    .await
}

#[tauri::command]
async fn contacts_delete_one(dir: String, id: i64) -> Result<String, String> {
    run_blocking(move || {
        let root = std::path::PathBuf::from(&dir);
        let mut contacts = read_contacts_json(&root)?;
        let before = contacts.len();
        contacts
            .retain(|contact| contact.get("id").and_then(serde_json::Value::as_i64) != Some(id));
        let deleted = contacts.len() != before;
        write_contacts_json(&root, &serde_json::Value::Array(contacts))?;
        if !deleted {
            return Ok(format!(
                "contact {id} was already absent from {}",
                root.display()
            ));
        }
        Ok(format!("deleted contact {id} from {}", root.display()))
    })
    .await
}

#[tauri::command]
async fn contacts_export(dir: String, format: String) -> Result<String, String> {
    let source = std::path::PathBuf::from(&dir).join("contacts.json");
    if !source.is_file() {
        return Err("save the contact workspace before exporting".into());
    }
    run_cli_async(vec![
        "contacts".into(),
        "--out".into(),
        dir,
        "--source-json".into(),
        source.to_string_lossy().into_owned(),
        "--format".into(),
        format,
    ])
    .await
}

#[tauri::command]
async fn contacts_import(dir: String, file: String) -> Result<String, String> {
    run_cli_async(vec![
        "contacts".into(),
        "--out".into(),
        dir,
        "--import".into(),
        file,
        "--format".into(),
        "json".into(),
    ])
    .await
}

#[tauri::command]
async fn contacts_import_source(dir: String, source: ContactSource) -> Result<String, String> {
    if !source.importable {
        return Err(source.detail);
    }
    match source.kind.as_str() {
        "thunderbird-sqlite" => {
            run_cli_async(vec![
                "contacts".into(),
                "--out".into(),
                dir,
                "--thunderbird".into(),
                source.path,
                "--format".into(),
                "json".into(),
            ])
            .await
        }
        _ => Err(format!("unsupported contact provider: {}", source.provider)),
    }
}

#[tauri::command]
async fn pick_contact_file() -> Result<Option<String>, String> {
    let file = rfd::AsyncFileDialog::new()
        .set_title("Import contacts")
        .add_filter("Contacts", &["vcf", "vcard", "csv", "json"])
        .pick_file()
        .await;
    Ok(file.map(|f| f.path().to_string_lossy().into_owned()))
}

#[tauri::command]
async fn pick_files() -> Result<Vec<String>, String> {
    let files = rfd::AsyncFileDialog::new()
        .set_title("Choose music files")
        .add_filter("Audio", &["mp3", "m4a", "mp4"])
        .pick_files()
        .await;
    Ok(files
        .map(|fs| {
            fs.into_iter()
                .map(|f| f.path().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default())
}

#[tauri::command]
async fn pick_folder(title: &str) -> Result<Option<String>, String> {
    let folder = rfd::AsyncFileDialog::new()
        .set_title(title)
        .pick_folder()
        .await;
    Ok(folder.map(|f| f.path().to_string_lossy().into_owned()))
}

pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            device_status,
            device_present,
            get_open_on_connect,
            set_open_on_connect,
            focus_main_window,
            get_music_folder,
            set_music_folder,
            get_photos_folder,
            set_photos_folder,
            get_photos_sync_mode,
            set_photos_sync_mode,
            get_contacts_folder,
            set_contacts_folder,
            get_contacts_sync_mode,
            set_contacts_sync_mode,
            contacts_detect_sources,
            contacts_get_source,
            contacts_set_source,
            prepare_audio,
            read_audio,
            phone_audio,
            phone_audio_cleanup,
            phone_audio_bytes,
            local_artwork,
            phone_artwork,
            trash_local,
            trash_local_photos,
            music_list_tsv,
            local_list,
            overview_counts,
            artwork_repair,
            export_pids,
            remove_pids,
            playlist_pids,
            playlists_list,
            playlist_create,
            playlist_rename,
            playlist_remove_pids,
            playlist_delete,
            sync_preview,
            sync_now,
            add_music,
            photos_list,
            photos_phone_list,
            photos_albums,
            photos_album_create,
            photos_album_delete,
            photos_album_add,
            photos_album_remove,
            photos_local_list,
            photos_local_source,
            photos_phone_cache,
            photos_pull,
            photos_pull_progress,
            photos_pull_skip_existing,
            photos_push,
            photos_push_progress,
            contacts_backup,
            contacts_list,
            contacts_device_source,
            contacts_apply,
            contacts_local_list,
            contacts_save,
            contacts_save_one,
            contacts_delete_one,
            contacts_export,
            contacts_import,
            contacts_import_source,
            pick_contact_file,
            pick_files,
            pick_folder
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
