//! Folder-backed channels. Powers the demo mode and the fault-injection tests.
//! Several processes may share one folder, which simulates several devices.
use super::{CHUNK, Channel, ChannelInfo, Msg, Remote};
use crate::{Error, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use tokio::sync::{mpsc, oneshot};

#[derive(Default, Clone)]
pub struct Faults {
    /// Fail every chunk call as if the network were gone.
    pub offline: bool,
    /// After this many more chunk calls, drop the connection once.
    pub drop_after_chunks: Option<u32>,
    /// Answer this many chunk calls with a one second flood wait.
    pub floods: u32,
    pub delay_ms: u64,
    pub public: bool,
}

pub struct LocalRemote {
    root: PathBuf,
    pub faults: Mutex<Faults>,
    pub uploads: AtomicU32,
    pub history_calls: AtomicU32,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    date: i64,
    text: String,
    doc: Option<(u64, String)>,
}

impl LocalRemote {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        std::fs::create_dir_all(&root)?;
        let delay_ms = std::env::var("STOWAGE_SIM_DELAY_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        Ok(Self {
            root,
            faults: Mutex::new(Faults {
                delay_ms,
                ..Default::default()
            }),
            uploads: AtomicU32::new(0),
            history_calls: AtomicU32::new(0),
        })
    }

    async fn chunk_call(&self) -> Result<()> {
        let (delay, result) = {
            let mut f = self.faults.lock().expect("fault lock");
            let result = if f.offline {
                Err(Error::Network("simulated outage".into()))
            } else if f.floods > 0 {
                f.floods -= 1;
                Err(Error::Flood(1))
            } else if f.drop_after_chunks == Some(0) {
                f.drop_after_chunks = None;
                Err(Error::Network("simulated disconnect".into()))
            } else {
                if let Some(n) = f.drop_after_chunks.as_mut() {
                    *n -= 1;
                }
                Ok(())
            };
            (f.delay_ms, result)
        };
        if delay > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
        }
        result
    }

    fn dir(&self, channel: i64) -> PathBuf {
        self.root.join(channel.to_string())
    }

    fn ids(&self, channel: i64) -> Result<Vec<i32>> {
        let mut ids: Vec<i32> = std::fs::read_dir(self.dir(channel))
            .map_err(|_| Error::NotFound("drive channel".into()))?
            .filter_map(|e| {
                e.ok()?
                    .file_name()
                    .to_str()?
                    .strip_suffix(".msg")?
                    .parse()
                    .ok()
            })
            .collect();
        ids.sort_unstable();
        Ok(ids)
    }

    /// Claim the next message id atomically, then publish the message.
    fn append(&self, channel: i64, msg: &Stored, data: Option<&std::path::Path>) -> Result<i32> {
        let dir = self.dir(channel);
        let mut id = self.ids(channel)?.last().copied().unwrap_or(0);
        // A persisted high-water mark keeps ids from being reused after deletes.
        let high: i32 = std::fs::read_to_string(dir.join("high"))
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        id = id.max(high);
        loop {
            id += 1;
            match std::fs::File::create_new(dir.join(format!("{id}.claim"))) {
                Ok(_) => break,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        if let Some(src) = data {
            std::fs::rename(src, dir.join(format!("{id}.bin")))?;
        }
        let tmp = dir.join(format!("{id}.tmp"));
        std::fs::write(&tmp, serde_json::to_vec(msg)?)?;
        std::fs::rename(tmp, dir.join(format!("{id}.msg")))?;
        std::fs::write(dir.join("high"), id.to_string())?;
        Ok(id)
    }

    fn read(&self, channel: i64, id: i32) -> Result<Stored> {
        let raw = std::fs::read(self.dir(channel).join(format!("{id}.msg")))
            .map_err(|_| Error::NotFound(format!("message {id}")))?;
        Ok(serde_json::from_slice(&raw)?)
    }
}

fn now() -> i64 {
    crate::engine::now()
}

#[async_trait]
impl Remote for LocalRemote {
    async fn list_drives(&self) -> Result<Vec<Channel>> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(&self.root)? {
            let Some(id) = e?.file_name().to_str().and_then(|s| s.parse::<i64>().ok()) else {
                continue;
            };
            if let Some(first) = self.ids(id)?.first() {
                out.push(Channel {
                    id,
                    descriptor: self.read(id, *first)?.text,
                });
            }
        }
        out.sort_by_key(|c| c.id);
        Ok(out)
    }

    async fn create_drive(&self, _title: &str, descriptor: &str) -> Result<i64> {
        let id = (u64::from_be_bytes(crate::crypto::random()) >> 16) as i64;
        std::fs::create_dir_all(self.dir(id))?;
        self.append(
            id,
            &Stored {
                date: now(),
                text: descriptor.into(),
                doc: None,
            },
            None,
        )?;
        Ok(id)
    }

    async fn channel_info(&self, channel: i64) -> Result<ChannelInfo> {
        self.ids(channel)?;
        let public = self.faults.lock().expect("fault lock").public;
        Ok(ChannelInfo { public, members: 1 })
    }

    async fn history(&self, channel: i64, after: i32) -> Result<Vec<Msg>> {
        if self.faults.lock().expect("fault lock").offline {
            return Err(Error::Network("simulated outage".into()));
        }
        self.history_calls.fetch_add(1, Ordering::Relaxed);
        let mut out = Vec::new();
        for id in self.ids(channel)?.into_iter().filter(|i| *i > after) {
            let m = self.read(channel, id)?;
            out.push(Msg {
                id,
                date: m.date,
                text: m.text,
                doc: m.doc,
            });
        }
        Ok(out)
    }

    async fn send_text(&self, channel: i64, text: &str) -> Result<i32> {
        if self.faults.lock().expect("fault lock").offline {
            return Err(Error::Network("simulated outage".into()));
        }
        if text.len() > crate::format::TEXT_LIMIT {
            return Err(Error::Invalid("message too long".into()));
        }
        self.append(
            channel,
            &Stored {
                date: now(),
                text: text.into(),
                doc: None,
            },
            None,
        )
    }

    async fn upload(
        &self,
        channel: i64,
        caption: oneshot::Receiver<String>,
        name: &str,
        size: u64,
        mut chunks: mpsc::Receiver<Vec<u8>>,
    ) -> Result<i32> {
        let tmp = self
            .dir(channel)
            .join(format!("{}.upload", crate::crypto::random_id()));
        let mut file = std::fs::File::create(&tmp)?;
        let mut written = 0u64;
        let result = async {
            while let Some(chunk) = chunks.recv().await {
                self.chunk_call().await?;
                file.write_all(&chunk)?;
                written += chunk.len() as u64;
            }
            if written != size {
                return Err(Error::Network("upload ended early".into()));
            }
            let caption = caption
                .await
                .map_err(|_| Error::Network("upload ended early".into()))?;
            if caption.len() > crate::format::CAPTION_LIMIT {
                return Err(Error::Invalid("caption too long".into()));
            }
            Ok(caption)
        }
        .await;
        let caption = match result {
            Ok(c) => c,
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
        };
        self.uploads.fetch_add(1, Ordering::Relaxed);
        let msg = Stored {
            date: now(),
            text: caption,
            doc: Some((size, name.into())),
        };
        self.append(channel, &msg, Some(&tmp))
    }

    async fn download_chunk(&self, channel: i64, msg: i32, offset: u64) -> Result<Vec<u8>> {
        self.chunk_call().await?;
        self.read(channel, msg)?;
        let mut f = std::fs::File::open(self.dir(channel).join(format!("{msg}.bin")))
            .map_err(|_| Error::NotFound(format!("file data of message {msg}")))?;
        f.seek(SeekFrom::Start(offset))?;
        let mut buf = Vec::with_capacity(CHUNK);
        f.take(CHUNK as u64).read_to_end(&mut buf)?;
        Ok(buf)
    }

    async fn forward(&self, from: i64, to: i64, msg: i32) -> Result<i32> {
        let m = self.read(from, msg)?;
        let tmp = self
            .dir(to)
            .join(format!("{}.upload", crate::crypto::random_id()));
        let src = self.dir(from).join(format!("{msg}.bin"));
        if m.doc.is_some() {
            std::fs::copy(&src, &tmp)?;
        }
        let data = m.doc.is_some().then_some(tmp.as_path());
        self.append(to, &m, data)
    }

    async fn delete(&self, channel: i64, msgs: &[i32]) -> Result<()> {
        for id in msgs {
            for ext in ["msg", "bin"] {
                let _ = std::fs::remove_file(self.dir(channel).join(format!("{id}.{ext}")));
            }
        }
        Ok(())
    }
}
