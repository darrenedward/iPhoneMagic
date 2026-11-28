//! Device connection glue: usbmuxd -> lockdown -> AFC.

use idevice::services::afc::AfcClient;
use idevice::services::lockdown::LockdownClient;
use idevice::services::notification_proxy::NotificationProxyClient;
use idevice::services::screenshotr::ScreenshotService;
use idevice::usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection, UsbmuxdDevice};
use idevice::{provider::IdeviceProvider, IdeviceService};

pub const LABEL: &str = "iphonemagic";

pub struct DeviceLink {
    pub provider: idevice::provider::UsbmuxdProvider,
    pub udid: String,
}

/// Find the first USB-attached device and build a reusable provider.
pub async fn find_device() -> anyhow::Result<DeviceLink> {
    let addr = UsbmuxdAddr::default();
    let mut mux = UsbmuxdConnection::default().await?;
    let devs: Vec<UsbmuxdDevice> = mux.get_devices().await?;
    let dev = devs
        .into_iter()
        .find(|d| matches!(d.connection_type, Connection::Usb))
        .ok_or_else(|| anyhow::anyhow!("no USB device found (is the phone plugged in?)"))?;
    let udid = dev.udid.clone();
    let provider = dev.to_provider(addr, LABEL);
    Ok(DeviceLink { provider, udid })
}

/// Open the raw lockdown service connection.
pub async fn lockdown(link: &DeviceLink) -> anyhow::Result<LockdownClient> {
    Ok(LockdownClient::connect(&link.provider).await?)
}

/// Open lockdown and establish the pairing-backed TLS session required before
/// requesting protected services such as MobileSync.
pub async fn lockdown_with_session(link: &DeviceLink) -> anyhow::Result<(LockdownClient, bool)> {
    let mut client = lockdown(link).await?;
    let legacy = client
        .start_session(&link.provider.get_pairing_file().await?)
        .await?;
    Ok((client, legacy))
}

/// Start com.apple.afc and return a connected AFC client.
pub async fn afc(link: &DeviceLink) -> anyhow::Result<AfcClient> {
    Ok(AfcClient::connect(&link.provider).await?)
}

/// Start com.apple.mobile.screenshotr and return a connected client.
pub async fn screenshotr(link: &DeviceLink) -> anyhow::Result<ScreenshotService> {
    Ok(ScreenshotService::connect(&link.provider).await?)
}

/// screenshotr via the iOS 17+ route: CoreDeviceProxy tunnel -> RSD handshake.
/// lockdown rejects com.apple.mobile.screenshotr with InvalidService there.
pub async fn screenshot_rsd(link: &DeviceLink) -> anyhow::Result<ScreenshotService> {
    use idevice::provider::RsdProvider;
    use idevice::services::core_device_proxy::CoreDeviceProxy;
    use idevice::services::rsd::RsdHandshake;

    let proxy = CoreDeviceProxy::connect(&link.provider).await?;
    let rsd_port = proxy.tunnel_info().server_rsd_port;
    let adapter = proxy.create_software_tunnel()?;
    let mut handle = adapter.to_async_handle();
    let rsd_stream = handle.connect_to_service_port(rsd_port).await?;
    let mut handshake = RsdHandshake::new(rsd_stream).await?;
    match handshake.connect::<ScreenshotService>(&mut handle).await {
        Ok(ss) => Ok(ss),
        Err(_) => anyhow::bail!("screenshotr is not available on this iOS version"),
    }
}

/// Start com.apple.mobile.notification_proxy (how iTunes/AMDPostNotification
/// signals sync start/finish to the device).
pub async fn notification_proxy(link: &DeviceLink) -> anyhow::Result<NotificationProxyClient> {
    Ok(NotificationProxyClient::connect(&link.provider).await?)
}

/// Wrap a library write in the iTunes sync lifecycle so medialibraryd
/// stands down while we swap the DB and reloads afterwards — no reboot.
pub async fn post_sync_started(np: &mut NotificationProxyClient) {
    for n in [
        "com.apple.itunes-mobdev.syncWillStart",
        "com.apple.itunes-mobdev.syncLockRequest",
        "com.apple.itunes-mobdev.syncDidStart",
    ] {
        if let Err(e) = np.post_notification(n).await {
            eprintln!("warn: post {n}: {e}");
        }
    }
}

pub async fn post_sync_finished(np: &mut NotificationProxyClient) {
    match np
        .post_notification("com.apple.itunes-mobdev.syncDidFinish")
        .await
    {
        Ok(()) => println!("posted syncDidFinish (no reboot needed)"),
        Err(e) => eprintln!("warn: post syncDidFinish: {e} — reboot to reload"),
    }
}
