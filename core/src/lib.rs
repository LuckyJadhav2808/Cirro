//! Stowage core: an unofficial cloud drive stored in the user's own Telegram channels.
pub mod api;
pub mod crypto;
pub mod engine;
pub mod error;
mod ffi;
pub mod format;
pub mod index;
pub mod media;
pub mod names;
pub mod remote;
pub mod share;
pub mod thumbs;
pub mod transfer;
pub mod update;
pub mod webdav;

pub use error::{Error, Result};
