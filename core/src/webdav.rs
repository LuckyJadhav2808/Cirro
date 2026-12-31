//! Loopback WebDAV server so users can browse or mount a drive in Explorer,
//! Finder, davfs2, or rclone without kernel drivers or extra servers.
//!
//! Each mount uses an unguessable random token path and is revoked on lock or
//! logout, matching the security model of `crate::media::MediaServer`.
//! `DELETE` moves items to Trash so accidental deletes remain recoverable.
use crate::engine::Drive;
use crate::index::Node;
use crate::{Result, crypto, names};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

const MAX_PUT_BYTES: u64 = 512 * 1024 * 1024;

pub struct WebDavUpload {
    pub account: String,
    pub channel: i64,
    pub parent: String,
    pub path: PathBuf,
    pub staging_dir: PathBuf,
}

#[derive(Clone)]
struct Mount {
    account: String,
    staging_root: PathBuf,
    drive: Arc<Drive>,
}

type Mounts = Arc<Mutex<HashMap<String, Mount>>>;

pub struct WebDavServer {
    pub port: u16,
    mounts: Mounts,
    uploads: mpsc::UnboundedSender<WebDavUpload>,
}

impl WebDavServer {
    pub async fn start() -> Result<(Self, mpsc::UnboundedReceiver<WebDavUpload>)> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let mounts: Mounts = Default::default();
        let (tx, rx) = mpsc::unbounded_channel();
        let shared = mounts.clone();
        let upload_tx = tx.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let mounts = shared.clone();
                let upload_tx = upload_tx.clone();
                tokio::spawn(async move {
                    let _ = serve(socket, mounts, upload_tx).await;
                });
            }
        });
        Ok((
            Self {
                port,
                mounts,
                uploads: tx,
            },
            rx,
        ))
    }

    pub fn mount(&self, account: String, staging_root: PathBuf, drive: Arc<Drive>) -> String {
        let token = crypto::hex(&crypto::random::<16>());
        let channel = drive.channel;
        let mut mounts = self.mounts.lock().expect("webdav lock");
        // Replace any existing mount for this drive so old tokens stop working.
        mounts.retain(|_, m| m.drive.channel != channel);
        mounts.insert(
            token.clone(),
            Mount {
                account,
                staging_root,
                drive,
            },
        );
        let _ = &self.uploads;
        format!("http://127.0.0.1:{}/{token}/", self.port)
    }

    pub fn unmount(&self, channel: Option<i64>) {
        let mut mounts = self.mounts.lock().expect("webdav lock");
        match channel {
            Some(c) => mounts.retain(|_, m| m.drive.channel != c),
            None => mounts.clear(),
        }
    }
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            let val = u8::from_str_radix(hex, 16).ok()?;
            out.push(val);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn percent_encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for b in segment.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Split a percent-encoded WebDAV sub-path into safe segments. Rejects `..`.
pub fn safe_segments(sub_path: &str) -> Option<Vec<String>> {
    let decoded = percent_decode(sub_path)?;
    let mut segments = Vec::new();
    for seg in decoded.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains('\0') {
            return None;
        }
        segments.push(seg.to_string());
    }
    Some(segments)
}

fn resolve_node(drive: &Drive, segments: &[String]) -> Option<Option<Node>> {
    let state = drive.state.lock().expect("state lock");
    if segments.is_empty() {
        return Some(None); // Root collection
    }
    let mut parent = String::new();
    let mut current: Option<Node> = None;
    for seg in segments {
        let lower = seg.to_lowercase();
        let next = state
            .nodes
            .values()
            .find(|n| !n.trashed && n.parent == parent && n.name.to_lowercase() == lower)?;
        parent = next.id.clone();
        current = Some(next.clone());
    }
    Some(current)
}

fn propfind_xml(base_href: &str, items: &[(String, bool, u64)]) -> String {
    let mut xml =
        String::from(r#"<?xml version="1.0" encoding="utf-8"?><D:multistatus xmlns:D="DAV:">"#);
    for (href, is_dir, size) in items {
        let full = if href.is_empty() {
            base_href.to_string()
        } else {
            format!("{base_href}{href}")
        };
        xml.push_str("<D:response><D:href>");
        xml.push_str(&xml_escape(&full));
        xml.push_str("</D:href><D:propstat><D:prop>");
        if *is_dir {
            xml.push_str("<D:resourcetype><D:collection/></D:resourcetype>");
        } else {
            xml.push_str("<D:resourcetype/>");
            xml.push_str(&format!("<D:getcontentlength>{size}</D:getcontentlength>"));
        }
        xml.push_str("</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>");
    }
    xml.push_str("</D:multistatus>");
    xml
}

async fn write_simple(socket: &mut TcpStream, status: &str, body: &str, ct: &str) -> Result<()> {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(resp.as_bytes()).await?;
    socket.shutdown().await?;
    Ok(())
}

fn parse_content_length(headers: &str) -> Option<u64> {
    headers.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case("content-length")
            .then(|| v.trim().parse::<u64>().ok())
            .flatten()
    })
}

async fn serve(
    mut socket: TcpStream,
    mounts: Mounts,
    uploads: mpsc::UnboundedSender<WebDavUpload>,
) -> Result<()> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        let n = socket.read(&mut buf).await?;
        if n == 0 || raw.len() > 16 * 1024 {
            return Ok(());
        }
        raw.extend_from_slice(&buf[..n]);
    };
    let head_bytes = &raw[..header_end];
    let body_prefix = &raw[header_end..];
    let head = String::from_utf8_lossy(head_bytes);
    let mut first = head.lines().next().unwrap_or("").split(' ');
    let (method, raw_path) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let path_only = raw_path.split('?').next().unwrap_or("");
    let trimmed = path_only.trim_start_matches('/');
    let (token, sub) = match trimmed.split_once('/') {
        Some((t, rest)) => (t, rest),
        None => (trimmed, ""),
    };
    let Some(mount) = mounts.lock().expect("webdav lock").get(token).cloned() else {
        return write_simple(&mut socket, "404 Not Found", "", "text/plain").await;
    };
    let drive = mount.drive;
    let Some(segments) = safe_segments(sub) else {
        return write_simple(&mut socket, "400 Bad Request", "", "text/plain").await;
    };

    match method {
        "OPTIONS" => {
            let resp = "HTTP/1.1 200 OK\r\nDAV: 1\r\nAllow: OPTIONS, PROPFIND, GET, HEAD, MKCOL, DELETE, PUT\r\nMS-Author-Via: DAV\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            socket.write_all(resp.as_bytes()).await?;
            socket.shutdown().await?;
            Ok(())
        }
        "PUT" => {
            let Some((raw_name, parent_segs)) = segments.split_last() else {
                return write_simple(
                    &mut socket,
                    "405 Method Not Allowed",
                    "Cannot PUT on root",
                    "text/plain",
                )
                .await;
            };
            let Some(len) = parse_content_length(&head) else {
                return write_simple(
                    &mut socket,
                    "411 Length Required",
                    "Content-Length required",
                    "text/plain",
                )
                .await;
            };
            if len > MAX_PUT_BYTES {
                return write_simple(
                    &mut socket,
                    "413 Payload Too Large",
                    "File exceeds WebDAV upload limit",
                    "text/plain",
                )
                .await;
            }
            let parent_id = match resolve_node(&drive, parent_segs) {
                Some(None) => String::new(),
                Some(Some(p)) if p.dir => p.id,
                _ => {
                    return write_simple(
                        &mut socket,
                        "409 Conflict",
                        "Parent missing",
                        "text/plain",
                    )
                    .await;
                }
            };
            let existing = resolve_node(&drive, &segments);
            if matches!(existing, Some(Some(ref n)) if n.dir) {
                return write_simple(
                    &mut socket,
                    "405 Method Not Allowed",
                    "Destination is a folder",
                    "text/plain",
                )
                .await;
            }
            let existed = matches!(existing, Some(Some(ref n)) if !n.dir);
            let safe_name = names::sanitize(raw_name);
            let staging_dir = mount
                .staging_root
                .join(format!("webdav-{}", crypto::random_id()));
            std::fs::create_dir_all(&staging_dir)?;
            let staged_path = staging_dir.join(&safe_name);
            let written_res: Result<()> = async {
                let mut file = tokio::fs::File::create(&staged_path).await?;
                let mut written = 0u64;
                if !body_prefix.is_empty() {
                    let take = body_prefix.len().min(len as usize);
                    file.write_all(&body_prefix[..take]).await?;
                    written += take as u64;
                }
                while written < len {
                    let want = ((len - written) as usize).min(buf.len());
                    let n = socket.read(&mut buf[..want]).await?;
                    if n == 0 {
                        return Err(crate::Error::Network("WebDAV PUT ended early".into()));
                    }
                    file.write_all(&buf[..n]).await?;
                    written += n as u64;
                }
                file.flush().await?;
                Ok(())
            }
            .await;
            if let Err(e) = written_res {
                let _ = std::fs::remove_dir_all(&staging_dir);
                return Err(e);
            }
            if uploads
                .send(WebDavUpload {
                    account: mount.account,
                    channel: drive.channel,
                    parent: parent_id,
                    path: staged_path,
                    staging_dir: staging_dir.clone(),
                })
                .is_err()
            {
                let _ = std::fs::remove_dir_all(&staging_dir);
                return write_simple(
                    &mut socket,
                    "503 Service Unavailable",
                    "Upload queue unavailable",
                    "text/plain",
                )
                .await;
            }
            write_simple(
                &mut socket,
                if existed {
                    "204 No Content"
                } else {
                    "201 Created"
                },
                "",
                "text/plain",
            )
            .await
        }
        "MKCOL" => {
            let Some((name, parent_segs)) = segments.split_last() else {
                return write_simple(
                    &mut socket,
                    "405 Method Not Allowed",
                    "Root already exists",
                    "text/plain",
                )
                .await;
            };
            let parent_id = match resolve_node(&drive, parent_segs) {
                Some(None) => String::new(),
                Some(Some(p)) if p.dir => p.id,
                _ => {
                    return write_simple(
                        &mut socket,
                        "409 Conflict",
                        "Parent missing",
                        "text/plain",
                    )
                    .await;
                }
            };
            if resolve_node(&drive, &segments).is_some() {
                return write_simple(
                    &mut socket,
                    "405 Method Not Allowed",
                    "Exists",
                    "text/plain",
                )
                .await;
            }
            drive.mkdir(&parent_id, name).await?;
            write_simple(&mut socket, "201 Created", "", "text/plain").await
        }
        "DELETE" => {
            let Some(Some(node)) = resolve_node(&drive, &segments) else {
                return write_simple(&mut socket, "404 Not Found", "", "text/plain").await;
            };
            // Move to Trash instead of permanent delete so accidental Explorer deletes are recoverable.
            drive
                .apply(vec![crate::format::Op::Trash {
                    ids: vec![node.id],
                    on: true,
                }])
                .await?;
            write_simple(&mut socket, "204 No Content", "", "text/plain").await
        }
        "PROPFIND" => {
            let depth = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("depth").then(|| v.trim())
                })
                .unwrap_or("1");
            let Some(resolved) = resolve_node(&drive, &segments) else {
                return write_simple(&mut socket, "404 Not Found", "", "text/plain").await;
            };
            let base = if segments.is_empty() {
                format!("/{token}/")
            } else {
                let encoded = segments
                    .iter()
                    .map(|s| percent_encode_segment(s))
                    .collect::<Vec<_>>()
                    .join("/");
                if resolved.as_ref().is_none_or(|n| n.dir) {
                    format!("/{token}/{encoded}/")
                } else {
                    format!("/{token}/{encoded}")
                }
            };
            let mut items = Vec::new();
            match resolved {
                None => {
                    items.push((String::new(), true, 0));
                    if depth != "0" {
                        let state = drive.state.lock().expect("state lock");
                        for n in state
                            .nodes
                            .values()
                            .filter(|n| !n.trashed && n.parent.is_empty())
                        {
                            let mut href = percent_encode_segment(&n.name);
                            if n.dir {
                                href.push('/');
                            }
                            items.push((href, n.dir, n.size));
                        }
                    }
                }
                Some(ref node) if node.dir => {
                    items.push((String::new(), true, 0));
                    if depth != "0" {
                        let state = drive.state.lock().expect("state lock");
                        for n in state
                            .nodes
                            .values()
                            .filter(|n| !n.trashed && n.parent == node.id)
                        {
                            let mut href = percent_encode_segment(&n.name);
                            if n.dir {
                                href.push('/');
                            }
                            items.push((href, n.dir, n.size));
                        }
                    }
                }
                Some(node) => {
                    items.push((String::new(), false, node.size));
                }
            }
            let xml = propfind_xml(&base, &items);
            write_simple(
                &mut socket,
                "207 Multi-Status",
                &xml,
                "application/xml; charset=utf-8",
            )
            .await
        }
        "GET" | "HEAD" => {
            let Some(Some(node)) = resolve_node(&drive, &segments) else {
                return write_simple(&mut socket, "404 Not Found", "", "text/plain").await;
            };
            if node.dir {
                return write_simple(
                    &mut socket,
                    "405 Method Not Allowed",
                    "Use PROPFIND on folders",
                    "text/plain",
                )
                .await;
            }
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
                node.size
            );
            socket.write_all(resp.as_bytes()).await?;
            let mut at = 0u64;
            while method == "GET" && at < node.size {
                let data = drive
                    .read_range(&node, at, (node.size - at).min(256 * 1024) as usize)
                    .await?;
                if data.is_empty() {
                    break;
                }
                socket.write_all(&data).await?;
                at += data.len() as u64;
            }
            socket.shutdown().await?;
            Ok(())
        }
        _ => {
            write_simple(
                &mut socket,
                "405 Method Not Allowed",
                "Read-only WebDAV mount",
                "text/plain",
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_segments_decodes_and_blocks_traversal() {
        assert_eq!(
            safe_segments("docs/my%20file.pdf"),
            Some(vec!["docs".into(), "my file.pdf".into()])
        );
        assert_eq!(safe_segments(""), Some(vec![]));
        assert_eq!(safe_segments("../secret"), None);
        assert_eq!(safe_segments("docs/%2e%2e/secret"), None);
    }

    #[test]
    fn propfind_xml_escapes_special_characters() {
        let xml = propfind_xml("/tok/", &[("a%26b.txt".into(), false, 42)]);
        assert!(xml.contains("<D:href>/tok/a%26b.txt</D:href>"));
        assert!(xml.contains("<D:getcontentlength>42</D:getcontentlength>"));
        let esc = xml_escape("a<b&c>\"'");
        assert_eq!(esc, "a&lt;b&amp;c&gt;&quot;&apos;");
    }

    #[test]
    fn split_last_separates_parent_and_leaf_safely() {
        let segs = safe_segments("Work/2026/Reports").unwrap();
        let (name, parent) = segs.split_last().unwrap();
        assert_eq!(name, "Reports");
        assert_eq!(parent, &["Work", "2026"]);
    }

    #[test]
    fn parses_content_length_case_insensitively() {
        assert_eq!(
            parse_content_length("PUT /a HTTP/1.1\r\ncontent-length: 42\r\n\r\n"),
            Some(42)
        );
        assert_eq!(
            parse_content_length("PUT /a HTTP/1.1\r\nContent-Length: 0\r\n\r\n"),
            Some(0)
        );
        assert_eq!(
            parse_content_length("PUT /a HTTP/1.1\r\nHost: x\r\n\r\n"),
            None
        );
    }
}
