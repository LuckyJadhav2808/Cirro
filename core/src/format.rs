//! Storage format v1. Append-only records; Telegram's message ids give every
//! device the same order. See docs/FORMAT.md.
use crate::crypto::{self, KeySlot, MasterKey};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 1;
const PREFIX: &str = "stw1:";
const DESCRIPTOR_PREFIX: &str = "stwd:";
/// Telegram's caption limit for non-Premium accounts.
pub const CAPTION_LIMIT: usize = 1024;
pub const TEXT_LIMIT: usize = 4096;

/// First record of a drive channel.
#[derive(Clone, Serialize, Deserialize)]
pub struct Descriptor {
    pub version: u32,
    pub drive: String,
    /// Plain name, or empty when `enc` is set.
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enc: Option<Encryption>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Encryption {
    pub password: KeySlot,
    pub recovery: KeySlot,
    pub sealed_name: String,
}

impl Descriptor {
    pub fn encode(&self) -> String {
        format!(
            "{DESCRIPTOR_PREFIX}{}",
            serde_json::to_string(self).unwrap_or_default()
        )
    }

    pub fn decode(text: &str) -> Result<Self> {
        let body = text
            .strip_prefix(DESCRIPTOR_PREFIX)
            .ok_or_else(|| Error::Invalid("not a drive descriptor".into()))?;
        let d: Descriptor = serde_json::from_str(body)?;
        if d.version > VERSION {
            return Err(Error::Invalid(
                "This drive was written by a newer version of the app. Please update.".into(),
            ));
        }
        Ok(d)
    }
}

/// Metadata of one stored file version.
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct FileMeta {
    pub id: String,
    /// Parent folder id; empty is the root.
    #[serde(default)]
    pub par: String,
    pub n: String,
    pub sz: u64,
    #[serde(default)]
    pub mt: i64,
    /// Identifies the stored content; copies share it.
    pub blob: String,
    pub parts: u32,
    /// Replace the content of an existing id, keeping the old one as a version.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rep: bool,
}

/// Where a part's bytes are and how to check them.
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct PartMeta {
    pub blob: String,
    pub i: u32,
    pub sz: u64,
    /// SHA-256 of the plaintext.
    pub h: String,
    /// Per-attempt key salt for encrypted drives (hex).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub salt: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "o", rename_all = "snake_case")]
pub enum Op {
    Mkdir {
        id: String,
        par: String,
        n: String,
    },
    Commit(FileMeta),
    Rename {
        id: String,
        n: String,
    },
    Move {
        id: String,
        par: String,
    },
    Trash {
        ids: Vec<String>,
        on: bool,
    },
    Delete {
        ids: Vec<String>,
    },
    Flags {
        ids: Vec<String>,
        #[serde(default)]
        fav: Option<bool>,
        #[serde(default)]
        hidden: Option<bool>,
        #[serde(default)]
        archived: Option<bool>,
    },
    Tags {
        id: String,
        tags: Vec<String>,
    },
    Icon {
        id: String,
        icon: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Record {
    /// Caption of a part of a multi-part file.
    Part(PartMeta),
    /// Caption of a single-part file: data and metadata in one message.
    File {
        file: FileMeta,
        part: PartMeta,
    },
    Ops {
        at: i64,
        ops: Vec<Op>,
    },
}

impl Record {
    pub fn encode(&self, key: Option<&MasterKey>) -> Result<String> {
        let json = serde_json::to_vec(self)?;
        Ok(match key {
            Some(k) => format!(
                "{PREFIX}e:{}",
                crypto::seal_b64(k, b"stowage/record/v1", &json)
            ),
            None => format!("{PREFIX}{}", String::from_utf8_lossy(&json)),
        })
    }

    /// `Ok(None)` means the text is not one of our records (e.g. a forwarded file).
    pub fn decode(text: &str, key: Option<&MasterKey>) -> Result<Option<Record>> {
        let Some(body) = text.strip_prefix(PREFIX) else {
            return Ok(None);
        };
        let json = match (body.strip_prefix("e:"), key) {
            (Some(sealed), Some(k)) => crypto::open_b64(k, b"stowage/record/v1", sealed)?,
            (Some(_), None) => return Err(Error::Locked),
            // Plain records are not trusted inside an encrypted drive.
            (None, Some(_)) => return Ok(None),
            (None, None) => body.as_bytes().to_vec(),
        };
        Ok(Some(serde_json::from_slice(&json)?))
    }
}

/// Split operations into records that each fit in one message.
pub fn pack_ops(at: i64, ops: Vec<Op>, key: Option<&MasterKey>) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut batch: Vec<Op> = Vec::new();
    let mut last = String::new();
    // Large id lists are split so a single op can never exceed a message.
    let ops = ops.into_iter().flat_map(|op| match op {
        Op::Trash { ids, on } => ids
            .chunks(50)
            .map(|c| Op::Trash {
                ids: c.to_vec(),
                on,
            })
            .collect(),
        Op::Delete { ids } => ids
            .chunks(50)
            .map(|c| Op::Delete { ids: c.to_vec() })
            .collect(),
        Op::Flags {
            ids,
            fav,
            hidden,
            archived,
        } => ids
            .chunks(50)
            .map(|c| Op::Flags {
                ids: c.to_vec(),
                fav,
                hidden,
                archived,
            })
            .collect(),
        other => vec![other],
    });
    for op in ops {
        batch.push(op);
        let text = Record::Ops {
            at,
            ops: batch.clone(),
        }
        .encode(key)?;
        if text.len() <= TEXT_LIMIT {
            last = text;
            continue;
        }
        let op = batch.pop().expect("just pushed");
        if batch.is_empty() {
            return Err(Error::Invalid("That change is too large to store".into()));
        }
        out.push(std::mem::take(&mut last));
        batch = vec![op];
        last = Record::Ops {
            at,
            ops: batch.clone(),
        }
        .encode(key)?;
    }
    if !batch.is_empty() {
        out.push(last);
    }
    Ok(out)
}
