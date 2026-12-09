pub mod afc;
pub mod catalog;
pub mod contacts;
pub mod control;
pub mod device;
pub mod error;
pub mod itunes_cdb;
pub mod library;
pub mod mobilesync;
pub mod musicmod;
pub mod musicplaylists;
pub mod sync;
pub mod photoalbums;
pub mod photoschema;
pub mod photometa;
pub mod photopush;
pub mod photosync;

#[cfg(feature = "gui")]
pub mod gui;

pub use error::AppError;
