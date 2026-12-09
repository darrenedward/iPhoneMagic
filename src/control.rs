//! File manager wrapper around AFC.
use thiserror::Error;
use tracing::info;

#[derive(Debug, Error)]
pub enum ControlError {
    #[error("unsupported: {0}")]
    NotSupported(String),
}

/// iGeneral AFF2 file service context (manage .ath etc.)
pub struct Control;

impl Control {
    pub async fn new() -> Self {
        Self
    }
    pub async fn dispatch(&self, argv: Option<Vec<String>>) -> Result<(), ControlError> {
        info!("Control::dispatch {:?}", argv);
        Ok(())
    }
}
