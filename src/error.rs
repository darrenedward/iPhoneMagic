use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("Pairing error: {0}")]
    Pairing(String),
    #[error("Device enumeration error: {0}")]
    Device(String),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde/json: {0}")]
    Serde(String),
    #[error("Unknown")]
    Unknown,
}
