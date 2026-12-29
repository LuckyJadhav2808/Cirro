//! Loopback-only HTTP server so players and viewers can seek inside files,
//! decrypting on the fly. Each URL carries an unguessable token.
use crate::engine::Drive;
use crate::index::Node;
use crate::{Result, crypto};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

type Entries = Arc<Mutex<HashMap<String, (Arc<Drive>, Node)>>>;

pub struct MediaServer {
    pub port: u16,
    entries: Entries,
}

fn content_type(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        // Never let stored HTML or SVG be interpreted as markup.
        _ => "application/octet-stream",
    }
}

impl MediaServer {
    pub async fn start() -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let entries: Entries = Default::default();
        let shared = entries.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let entries = shared.clone();
                tokio::spawn(async move {
                    let _ = serve(socket, entries).await;
                });
            }
        });
        Ok(Self { port, entries })
    }

    pub fn url(&self, drive: Arc<Drive>, node: Node) -> String {
        let token = crypto::hex(&crypto::random::<16>());
        let ext: String = crate::names::split_ext(&node.name)
            .1
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '.')
            .collect();
        let url = format!("http://127.0.0.1:{}/{token}/file{ext}", self.port);
        self.entries
            .lock()
            .expect("lock")
            .insert(token, (drive, node));
        url
    }

    /// Revoke every URL for a drive (on lock or logout).
    pub fn revoke(&self, channel: Option<i64>) {
        self.entries
            .lock()
            .expect("lock")
            .retain(|_, (d, _)| channel.is_some_and(|c| c != d.channel));
    }
}

async fn serve(mut socket: TcpStream, entries: Entries) -> Result<()> {
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = socket.read(&mut buf).await?;
        if n == 0 || head.len() > 16 * 1024 {
            return Ok(());
        }
        head.extend_from_slice(&buf[..n]);
    }
    let head = String::from_utf8_lossy(&head);
    let mut first = head.lines().next().unwrap_or("").split(' ');
    let (method, path) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let token = path.split('/').nth(1).unwrap_or("");
    let entry = entries.lock().expect("lock").get(token).cloned();
    let Some((drive, node)) = entry.filter(|_| matches!(method, "GET" | "HEAD")) else {
        socket
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await?;
        return Ok(());
    };
    let range = head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case("range")
            .then(|| v.trim().strip_prefix("bytes="))
            .flatten()
    });
    let size = node.size;
    let (start, end, partial) = match range.and_then(|r| r.split_once('-')) {
        Some(("", suffix)) => (size.saturating_sub(suffix.parse().unwrap_or(0)), size, true),
        Some((a, b)) => (
            a.parse().unwrap_or(0),
            b.parse::<u64>()
                .map_or(size, |b| b.saturating_add(1).min(size)),
            true,
        ),
        None => (0, size, false),
    };
    if partial && start >= end {
        let msg = format!(
            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{size}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        socket.write_all(msg.as_bytes()).await?;
        return Ok(());
    }
    let mut response = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n",
        if partial {
            "206 Partial Content"
        } else {
            "200 OK"
        },
        content_type(&node.name),
        end - start,
    );
    if partial {
        response += &format!("Content-Range: bytes {start}-{}/{size}\r\n", end - 1);
    }
    response += "\r\n";
    socket.write_all(response.as_bytes()).await?;
    let mut at = start;
    while method == "GET" && at < end {
        let data = drive.read_range(&node, at, (end - at) as usize).await?;
        if data.is_empty() {
            break;
        }
        socket.write_all(&data).await?;
        at += data.len() as u64;
    }
    socket.shutdown().await?;
    Ok(())
}
