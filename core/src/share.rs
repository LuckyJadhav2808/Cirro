//! Share links: a separately encrypted copy goes to the share server. The key
//! stays in the URL fragment, which browsers never send to the server.
use crate::crypto::PartCipher;
use crate::engine::Drive;
use crate::index::Node;
use crate::{Error, Result, crypto};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Serialize};

pub const SHARE_LIMIT: u64 = 25 * 1024 * 1024;
const SEGMENTS_PER_UPLOAD: usize = 8;

#[derive(Serialize, Deserialize, Clone)]
pub struct Share {
    pub id: String,
    pub url: String,
    pub name: String,
    pub expires: i64,
    pub server: String,
    /// Secret that allows revoking the link.
    pub token: String,
}

#[derive(Deserialize)]
struct Created {
    id: String,
    token: String,
}

fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| Error::Other(e.to_string()))
}

async fn check(response: reqwest::Result<reqwest::Response>) -> Result<reqwest::Response> {
    let response = response.map_err(|e| Error::Network(e.without_url().to_string()))?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let message = response
        .json::<serde_json::Value>()
        .await
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_string))
        .unwrap_or_else(|| status.to_string());
    Err(Error::Invalid(format!("Share server: {message}")))
}

fn check_server(server: &str) -> Result<&str> {
    let server = server.trim_end_matches('/');
    let local = server.starts_with("http://127.0.0.1") || server.starts_with("http://localhost");
    if server.starts_with("https://") || local {
        Ok(server)
    } else {
        Err(Error::Invalid(
            "The share server address must start with https://".into(),
        ))
    }
}

pub async fn create(drive: &Drive, node: &Node, server: &str, ttl_hours: u32) -> Result<Share> {
    let server = check_server(server)?;
    if node.dir {
        return Err(Error::Invalid("Folders cannot be shared as a link".into()));
    }
    if node.size > SHARE_LIMIT {
        return Err(Error::Invalid(
            "Share links are limited to 25 MB. Send the file directly instead.".into(),
        ));
    }
    let key = crypto::random::<32>();
    // A fresh random key per share; the part cipher layout is reused.
    let cipher = PartCipher::new(&key, b"stowage/share", "share", 0);
    let meta = serde_json::json!({"n": node.name, "sz": node.size}).to_string();
    let body = serde_json::json!({
        "cipherSize": crypto::cipher_len(node.size),
        "meta": B64.encode(crypto::seal(&key, b"stowage/share/meta", meta.as_bytes())),
        "ttlSeconds": ttl_hours.clamp(1, 168) * 3600,
    });
    let http = client()?;
    let created: Created = check(
        http.post(format!("{server}/api/shares"))
            .json(&body)
            .send()
            .await,
    )
    .await?
    .json()
    .await
    .map_err(|e| Error::Network(e.without_url().to_string()))?;
    let total = crypto::segments(node.size);
    let mut chunk = Vec::new();
    let mut index = 0u32;
    let mut at = 0u64;
    for segment in 0..total {
        let want = (node.size - at).min(crypto::SEG_PLAIN as u64) as usize;
        let mut plain = Vec::with_capacity(want);
        while plain.len() < want {
            let piece = drive
                .read_range(node, at + plain.len() as u64, want - plain.len())
                .await?;
            if piece.is_empty() {
                return Err(Error::Corrupt("file ended early".into()));
            }
            plain.extend(piece);
        }
        at += want as u64;
        chunk.extend(cipher.encrypt(segment, segment + 1 == total, &plain));
        if (segment + 1) % SEGMENTS_PER_UPLOAD as u64 == 0 || segment + 1 == total {
            check(
                http.put(format!("{server}/api/shares/{}/chunks/{index}", created.id))
                    .bearer_auth(&created.token)
                    .body(std::mem::take(&mut chunk))
                    .send()
                    .await,
            )
            .await?;
            index += 1;
        }
    }
    check(
        http.post(format!("{server}/api/shares/{}/complete", created.id))
            .bearer_auth(&created.token)
            .send()
            .await,
    )
    .await?;
    let fragment = data_encoding::BASE64URL_NOPAD.encode(&key);
    Ok(Share {
        url: format!("{server}/s/{}#{fragment}", created.id),
        id: created.id,
        name: node.name.clone(),
        expires: crate::engine::now() + i64::from(ttl_hours.clamp(1, 168)) * 3600,
        server: server.into(),
        token: created.token,
    })
}

pub async fn revoke(share: &Share) -> Result<()> {
    let url = format!("{}/api/shares/{}", check_server(&share.server)?, share.id);
    check(client()?.delete(url).bearer_auth(&share.token).send().await).await?;
    Ok(())
}
