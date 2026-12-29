//! Where bytes and records live: Telegram, or a local folder for demo and tests.
pub mod local;
pub mod telegram;

use crate::Result;
use async_trait::async_trait;
use tokio::sync::{mpsc, oneshot};

/// Transfer unit. A divisor of 1 MiB, as Telegram requires.
pub const CHUNK: usize = 512 * 1024;

#[derive(Debug, Clone)]
pub struct Channel {
    pub id: i64,
    /// Text of the drive descriptor message.
    pub descriptor: String,
}

#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct ChannelInfo {
    pub public: bool,
    pub members: u32,
}

#[derive(Debug, Clone)]
pub struct Msg {
    pub id: i32,
    pub date: i64,
    pub text: String,
    /// Size and file name when the message carries a document.
    pub doc: Option<(u64, String)>,
}

#[async_trait]
pub trait Remote: Send + Sync {
    async fn list_drives(&self) -> Result<Vec<Channel>>;
    async fn create_drive(&self, title: &str, descriptor: &str) -> Result<i64>;
    async fn channel_info(&self, channel: i64) -> Result<ChannelInfo>;
    /// Messages with id greater than `after`, oldest first.
    async fn history(&self, channel: i64, after: i32) -> Result<Vec<Msg>>;
    async fn send_text(&self, channel: i64, text: &str) -> Result<i32>;
    /// Upload a document from `CHUNK` sized pieces; `size` is at least 1.
    /// The caption arrives once all data has been read.
    async fn upload(
        &self,
        channel: i64,
        caption: oneshot::Receiver<String>,
        name: &str,
        size: u64,
        chunks: mpsc::Receiver<Vec<u8>>,
    ) -> Result<i32>;
    /// Read one chunk at an offset that is a multiple of `CHUNK`.
    async fn download_chunk(&self, channel: i64, msg: i32, offset: u64) -> Result<Vec<u8>>;
    /// Server-side copy of a message between channels.
    async fn forward(&self, from: i64, to: i64, msg: i32) -> Result<i32>;
    async fn delete(&self, channel: i64, msgs: &[i32]) -> Result<()>;
}
