//! Device enumeration, safe wrapper around `ios_core::list_devices()`

use thiserror::Error;

#[derive(Debug, Clone)]
pub struct DeviceEntry {
    pub udid: String,
    pub product_id: u16,
    pub connection_type: String,
}

#[derive(Debug, Error)]
pub enum DeviceError {
    #[error("no devices")]
    NotFound(String),
    #[error("enumeration failed: {0}")]
    Enumeration(String),
}

pub async fn list_devices() -> Result<Vec<DeviceEntry>, DeviceError> {
    let raw = ios_core::list_devices()
        .await
        .map_err(|e| DeviceError::Enumeration(e.to_string()))?;

    Ok(raw
        .into_iter()
        .map(|d| DeviceEntry {
            udid: d.udid,
            product_id: d.product_id,
            connection_type: d.connection_type,
        })
        .collect())
}
