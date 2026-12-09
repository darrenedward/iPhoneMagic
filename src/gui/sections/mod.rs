//! Section bodies. Each returns an optional worker command so the caller can
//! dispatch it after the frame's borrows are done.

pub mod contacts;
pub mod contacts_wizard;
pub mod files;
pub mod music;
pub mod music_helpers;
pub mod photos;
pub mod photos_local;
pub mod photos_overlays;
pub mod photos_wizard;
