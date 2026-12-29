//! Operations on one drive.
use crate::crypto::{self, MasterKey, PartCipher, SEG_CIPHER, SEG_PLAIN};
use crate::format::{Descriptor, Encryption, FileMeta, Op, PartMeta, Record, pack_ops};
use crate::index::{Node, PartLoc, State};
use crate::remote::{CHUNK, Msg, Remote};
use crate::{Error, Result, names};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

/// Plaintext bytes per stored part (~64 MiB). Small enough to resume cheaply and
/// far below Telegram's per-file limit for Free accounts.
pub const PART_SIZE: u64 = SEG_PLAIN as u64 * 1024;
const PARALLEL_DOWNLOADS: usize = 4;
/// Unreferenced parts younger than this may belong to another device's upload.
const ORPHAN_AGE: i64 = 48 * 3600;

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Shared bandwidth limit; 0 means unlimited.
#[derive(Default)]
pub struct Limiter {
    pub bytes_per_sec: AtomicU64,
    next: Mutex<Option<tokio::time::Instant>>,
}

impl Limiter {
    pub async fn take(&self, bytes: usize) {
        let rate = self.bytes_per_sec.load(Ordering::Relaxed);
        if rate == 0 {
            return;
        }
        let at = {
            let mut next = self.next.lock().expect("limiter lock");
            let start = next
                .unwrap_or_else(tokio::time::Instant::now)
                .max(tokio::time::Instant::now());
            *next = Some(start + std::time::Duration::from_secs_f64(bytes as f64 / rate as f64));
            start
        };
        tokio::time::sleep_until(at).await;
    }
}

/// Persisted progress of one upload.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Upload {
    pub path: PathBuf,
    pub parent: String,
    pub name: String,
    /// Fixed before the first attempt, so a repeated commit is ignored.
    pub id: String,
    pub blob: String,
    pub size: u64,
    pub mtime: i64,
    pub replace: bool,
    #[serde(default)]
    pub done_parts: u32,
    /// Set once data has been sent, so a retry first checks what arrived.
    #[serde(default)]
    pub started: bool,
    /// Telegram `file_id` for resuming an in-flight `SaveBigFilePart` upload.
    #[serde(default)]
    pub part_file_id: Option<i64>,
    /// Salt bound to `part_file_id` so an encrypted retry never reuses a nonce with new data.
    #[serde(default)]
    pub part_salt: String,
    /// Number of contiguous confirmed chunks uploaded for the current part.
    #[serde(default)]
    pub part_done_chunks: u32,
}

impl Upload {
    pub fn new(path: &Path, parent: &str, name: &str) -> Result<Self> {
        let meta = std::fs::metadata(path)?;
        if !meta.is_file() {
            return Err(Error::Invalid(format!("{} is not a file", path.display())));
        }
        Ok(Self {
            path: path.into(),
            parent: parent.into(),
            name: names::sanitize(name),
            id: crypto::random_id(),
            blob: crypto::random_id(),
            size: meta.len(),
            mtime: mtime_of(&meta),
            replace: false,
            done_parts: 0,
            started: false,
            part_file_id: None,
            part_salt: String::new(),
            part_done_chunks: 0,
        })
    }

    pub fn begin_part_resume(&mut self, file_id: i64, salt_hex: String) {
        self.part_file_id = Some(file_id);
        self.part_salt = salt_hex;
        self.part_done_chunks = 0;
    }

    pub fn advance_part_chunk(&mut self, done_chunks: u32) {
        if done_chunks > self.part_done_chunks {
            self.part_done_chunks = done_chunks;
        }
    }

    pub fn clear_part_resume(&mut self) {
        self.part_file_id = None;
        self.part_salt.clear();
        self.part_done_chunks = 0;
    }

    pub fn resume_offset_bytes(&self, chunk_size: u64) -> u64 {
        self.part_done_chunks as u64 * chunk_size
    }
}

fn remote_part_name(encrypted: bool, file_name: &str, part_index: u32, parts: u32) -> String {
    if encrypted {
        return "part.bin".into();
    }
    if parts <= 1 {
        names::sanitize(file_name)
    } else {
        format!("{}.part{:03}", names::sanitize(file_name), part_index + 1)
    }
}

pub fn mtime_of(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

pub struct Drive {
    pub channel: i64,
    pub descriptor: Descriptor,
    pub remote: Arc<dyn Remote>,
    pub part_size: u64,
    key: Option<MasterKey>,
    pub state: Mutex<State>,
    /// Encrypted-as-stored message cache for offline browsing.
    cache: PathBuf,
}

#[derive(serde::Serialize, Default)]
pub struct Health {
    pub damaged: Vec<Node>,
    pub leftover_messages: Vec<i32>,
    pub public: bool,
    pub members: u32,
}

/// Returns the descriptor and, for encrypted drives, the one-time recovery key.
pub fn new_descriptor(
    name: &str,
    password: Option<&str>,
) -> Result<(Descriptor, Option<MasterKey>, Option<String>)> {
    let name = names::sanitize(name);
    let mut d = Descriptor {
        version: crate::format::VERSION,
        drive: crypto::random_id(),
        name: name.clone(),
        enc: None,
    };
    let Some(password) = password else {
        return Ok((d, None, None));
    };
    if password.chars().count() < 8 {
        return Err(Error::Invalid(
            "Use a password of at least 8 characters".into(),
        ));
    }
    let master = crypto::random::<32>();
    let recovery = crypto::new_recovery_key();
    d.name = String::new();
    d.enc = Some(Encryption {
        password: crypto::KeySlot::wrap(&master, password)?,
        recovery: crypto::KeySlot::wrap(&master, &recovery)?,
        sealed_name: crypto::seal_b64(&master, b"stowage/name/v1", name.as_bytes()),
    });
    Ok((d, Some(master), Some(recovery)))
}

/// Try the password, then the recovery key.
pub fn unlock(d: &Descriptor, secret: &str) -> Result<MasterKey> {
    let enc = d
        .enc
        .as_ref()
        .ok_or_else(|| Error::Invalid("This drive is not encrypted".into()))?;
    enc.password
        .unwrap(secret)
        .or_else(|_| enc.recovery.unwrap(&crypto::normalize_recovery_key(secret)))
}

/// Re-wrap an encrypted drive's master key with a new password and optionally
/// a new recovery key. File data does not change.
pub fn rotate_descriptor(
    d: &Descriptor,
    master: &MasterKey,
    new_password: &str,
    rotate_recovery: bool,
) -> Result<(Descriptor, Option<String>)> {
    let enc = d
        .enc
        .as_ref()
        .ok_or_else(|| Error::Invalid("This drive is not encrypted".into()))?;
    if new_password.chars().count() < 8 {
        return Err(Error::Invalid(
            "Use a password of at least 8 characters".into(),
        ));
    }
    let (recovery_slot, new_recovery) = if rotate_recovery {
        let key = crypto::new_recovery_key();
        (crypto::KeySlot::wrap(master, &key)?, Some(key))
    } else {
        (enc.recovery.clone(), None)
    };
    let mut updated = d.clone();
    updated.enc = Some(Encryption {
        password: crypto::KeySlot::wrap(master, new_password)?,
        recovery: recovery_slot,
        sealed_name: enc.sealed_name.clone(),
    });
    Ok((updated, new_recovery))
}

impl Drive {
    /// Load from the local cache only; call `sync` to talk to the server.
    pub fn open(
        remote: Arc<dyn Remote>,
        channel: i64,
        descriptor: Descriptor,
        key: Option<MasterKey>,
        cache: PathBuf,
    ) -> Result<Self> {
        if descriptor.enc.is_some() && key.is_none() {
            return Err(Error::Locked);
        }
        let drive = Self {
            channel,
            descriptor,
            remote,
            part_size: PART_SIZE,
            key,
            state: Default::default(),
            cache,
        };
        if let Some(snap_state) = drive.load_snapshot() {
            *drive.state.lock().expect("state lock") = snap_state;
        } else {
            let cached = drive.cached()?;
            let mut state = drive.state.lock().expect("state lock");
            for m in &cached {
                state.apply(m, drive.key.as_ref());
            }
            drop(state);
            let _ = drive.save_snapshot();
        }
        Ok(drive)
    }

    /// Re-wrap the drive master key with a new password (and optional new recovery key)
    /// and append the updated descriptor to the channel log.
    pub async fn rotate_keys(
        &self,
        new_password: &str,
        rotate_recovery: bool,
    ) -> Result<(Descriptor, Option<String>)> {
        let master = self.key.as_ref().ok_or(Error::Locked)?;
        let (updated, recovery) =
            rotate_descriptor(&self.descriptor, master, new_password, rotate_recovery)?;
        self.remote
            .send_text(self.channel, &updated.encode())
            .await?;
        Ok((updated, recovery))
    }

    pub fn master_key(&self) -> Option<&MasterKey> {
        self.key.as_ref()
    }

    pub fn name(&self) -> String {
        match (&self.descriptor.enc, &self.key) {
            (Some(e), Some(k)) => crypto::open_b64(k, b"stowage/name/v1", &e.sealed_name)
                .ok()
                .and_then(|b| String::from_utf8(b).ok())
                .unwrap_or_default(),
            _ => self.descriptor.name.clone(),
        }
    }

    fn cache_db(&self) -> Result<rusqlite::Connection> {
        let db = rusqlite::Connection::open(&self.cache)?;
        db.busy_timeout(std::time::Duration::from_secs(10))?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS msg(channel INTEGER, id INTEGER, date INTEGER, text TEXT,
               size INTEGER, name TEXT, PRIMARY KEY(channel, id));
             CREATE TABLE IF NOT EXISTS mark(channel INTEGER PRIMARY KEY, id INTEGER);
             CREATE TABLE IF NOT EXISTS snap(channel INTEGER PRIMARY KEY, data BLOB);",
        )?;
        Ok(db)
    }

    fn load_snapshot(&self) -> Option<State> {
        let db = self.cache_db().ok()?;
        let raw: Vec<u8> = db
            .query_row(
                "SELECT data FROM snap WHERE channel=?1",
                [self.channel],
                |r| r.get(0),
            )
            .ok()?;
        let json = match &self.key {
            Some(k) => crypto::open(k, b"stowage/snapshot/v1", &raw).ok()?,
            None => raw,
        };
        let snap: crate::index::IndexSnapshot = serde_json::from_slice(&json).ok()?;
        State::from_snapshot(snap).ok()
    }

    fn save_snapshot(&self) -> Result<()> {
        let snap = self.state.lock().expect("state lock").to_snapshot();
        let json = serde_json::to_vec(&snap)?;
        let data = match &self.key {
            Some(k) => crypto::seal(k, b"stowage/snapshot/v1", &json),
            None => json,
        };
        self.cache_db()?.execute(
            "INSERT OR REPLACE INTO snap VALUES (?1, ?2)",
            rusqlite::params![self.channel, data],
        )?;
        Ok(())
    }

    fn cached(&self) -> Result<Vec<Msg>> {
        let db = self.cache_db()?;
        let mut stmt =
            db.prepare("SELECT id,date,text,size,name FROM msg WHERE channel=?1 ORDER BY id")?;
        let rows = stmt.query_map([self.channel], |r| {
            let size: Option<i64> = r.get(3)?;
            let name: Option<String> = r.get(4)?;
            Ok(Msg {
                id: r.get(0)?,
                date: r.get(1)?,
                text: r.get(2)?,
                doc: size.map(|s| (s as u64, name.unwrap_or_default())),
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    fn store(&self, msgs: &[Msg], replace: bool) -> Result<()> {
        let mut db = self.cache_db()?;
        let tx = db.transaction()?;
        if replace {
            tx.execute("DELETE FROM msg WHERE channel=?1", [self.channel])?;
        }
        {
            let mut stmt = tx.prepare("INSERT OR REPLACE INTO msg VALUES (?1,?2,?3,?4,?5,?6)")?;
            for m in msgs {
                stmt.execute(rusqlite::params![
                    self.channel,
                    m.id,
                    m.date,
                    m.text,
                    m.doc.as_ref().map(|d| d.0 as i64),
                    m.doc.as_ref().map(|d| d.1.clone()),
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Fetch new messages. A `full` sync rebuilds from the channel, which also
    /// notices messages edited or deleted in other apps.
    pub async fn sync(&self, full: bool) -> Result<()> {
        // `synced` only moves here: messages we recorded ourselves must not hide
        // ones other devices sent before them.
        let synced = if full { 0 } else { self.watermark()? };
        // A small overlap catches messages that were published out of order.
        let msgs = self
            .remote
            .history(self.channel, (synced - 20).max(0))
            .await?;
        let fresh: Vec<&Msg> = {
            let db = self.cache_db()?;
            let mut known = db.prepare("SELECT 1 FROM msg WHERE channel=?1 AND id=?2")?;
            let mut fresh = Vec::new();
            for m in &msgs {
                if !known.exists([self.channel, m.id as i64])? {
                    fresh.push(m);
                }
            }
            fresh
        };
        self.store(&msgs, full)?;
        if let Some(last) = msgs.last() {
            self.cache_db()?.execute(
                "INSERT OR REPLACE INTO mark VALUES (?1, ?2)",
                [self.channel, last.id as i64],
            )?;
        }
        let late = {
            let state = self.state.lock().expect("state lock");
            fresh.iter().any(|m| m.id < state.last_msg)
        };
        let changed = full || late || !fresh.is_empty();
        if full || late {
            self.refold()?;
        } else if !fresh.is_empty() {
            let mut state = self.state.lock().expect("state lock");
            for m in fresh {
                state.apply(m, self.key.as_ref());
            }
        }
        if changed {
            let _ = self.save_snapshot();
        }
        Ok(())
    }

    fn watermark(&self) -> Result<i32> {
        let db = self.cache_db()?;
        let mark = db.query_row(
            "SELECT id FROM mark WHERE channel=?1",
            [self.channel],
            |r| r.get(0),
        );
        Ok(mark.unwrap_or(0))
    }

    fn refold(&self) -> Result<()> {
        let all = self.cached()?;
        let mut state = self.state.lock().expect("state lock");
        let revision = state.revision;
        *state = State::default();
        state.revision = revision + 1;
        for m in &all {
            state.apply(m, self.key.as_ref());
        }
        Ok(())
    }

    /// Apply a message this device just sent, without asking the server again.
    fn record(&self, id: i32, text: String, doc: Option<(u64, String)>) -> Result<()> {
        let msg = Msg {
            id,
            date: now(),
            text,
            doc,
        };
        self.store(std::slice::from_ref(&msg), false)?;
        let mut state = self.state.lock().expect("state lock");
        if id > state.last_msg {
            state.apply(&msg, self.key.as_ref());
            return Ok(());
        }
        drop(state);
        self.refold()
    }

    pub async fn apply(&self, ops: Vec<Op>) -> Result<()> {
        for text in pack_ops(now(), ops, self.key.as_ref())? {
            let id = self.remote.send_text(self.channel, &text).await?;
            self.record(id, text, None)?;
        }
        Ok(())
    }

    pub fn node(&self, id: &str) -> Result<Node> {
        self.state
            .lock()
            .expect("state lock")
            .nodes
            .get(id)
            .cloned()
            .ok_or_else(|| Error::NotFound("item".into()))
    }

    pub async fn mkdir(&self, parent: &str, name: &str) -> Result<String> {
        let id = crypto::random_id();
        self.apply(vec![Op::Mkdir {
            id: id.clone(),
            par: parent.into(),
            n: names::sanitize(name),
        }])
        .await?;
        Ok(id)
    }

    /// Copy within the drive. Stored data is shared, so nothing is re-uploaded.
    pub async fn copy(&self, ids: &[String], parent: &str) -> Result<()> {
        let mut ops = Vec::new();
        {
            let state = self.state.lock().expect("state lock");
            let mut queue: VecDeque<(String, String)> = ids
                .iter()
                .map(|i| (i.clone(), parent.to_string()))
                .collect();
            for id in ids {
                if state.within(parent, id) {
                    return Err(Error::Invalid(
                        "A folder cannot be copied into itself".into(),
                    ));
                }
            }
            while let Some((source, target)) = queue.pop_front() {
                let Some(n) = state.nodes.get(&source) else {
                    continue;
                };
                let id = crypto::random_id();
                if n.dir {
                    ops.push(Op::Mkdir {
                        id: id.clone(),
                        par: target,
                        n: n.name.clone(),
                    });
                    for child in state
                        .nodes
                        .values()
                        .filter(|c| c.parent == source && !c.trashed)
                    {
                        queue.push_back((child.id.clone(), id.clone()));
                    }
                } else {
                    ops.push(Op::Commit(FileMeta {
                        id,
                        par: target,
                        n: n.name.clone(),
                        sz: n.size,
                        mt: n.modified,
                        blob: n.blob.clone(),
                        parts: n.parts,
                        rep: false,
                    }));
                }
            }
        }
        self.apply(ops).await
    }

    pub async fn restore_version(&self, id: &str, blob: &str) -> Result<()> {
        let n = self.node(id)?;
        let v = n
            .versions
            .iter()
            .find(|v| v.blob == blob)
            .ok_or_else(|| Error::NotFound("version".into()))?;
        self.apply(vec![Op::Commit(FileMeta {
            id: n.id.clone(),
            par: n.parent.clone(),
            n: n.name.clone(),
            sz: v.size,
            mt: v.modified,
            blob: v.blob.clone(),
            parts: v.parts,
            rep: true,
        })])
        .await
    }

    /// Permanently delete, removing stored data nothing else refers to.
    pub async fn delete_forever(&self, ids: Vec<String>) -> Result<()> {
        // Decide from the newest state: another device may have copied the file.
        self.sync(false).await?;
        let before = self.state.lock().expect("state lock").referenced();
        self.apply(vec![Op::Delete { ids }]).await?;
        // Re-sync before deleting physical blobs to narrow the concurrent delete+copy race.
        self.sync(false).await?;
        let doomed: Vec<i32> = {
            let state = self.state.lock().expect("state lock");
            let after = state.referenced();
            before
                .difference(&after)
                .filter_map(|b| state.blobs.get(b))
                .flat_map(|p| p.values().map(|l| l.msg))
                .collect()
        };
        if !doomed.is_empty() {
            self.remote.delete(self.channel, &doomed).await?;
        }
        self.sync(true).await
    }

    pub async fn health(&self) -> Result<Health> {
        self.sync(true).await?;
        let info = self.remote.channel_info(self.channel).await?;
        let state = self.state.lock().expect("state lock");
        let referenced = state.referenced();
        let damaged = state
            .nodes
            .values()
            .filter(|n| !n.dir && state.parts(&n.blob, n.parts).is_none())
            .cloned()
            .collect();
        let cutoff = now() - ORPHAN_AGE;
        let leftover_messages = state
            .blobs
            .iter()
            .filter(|(blob, parts)| {
                !referenced.contains(*blob) && parts.values().all(|p| p.date < cutoff && !p.raw)
            })
            .flat_map(|(_, parts)| parts.values().map(|p| p.msg))
            .collect();
        Ok(Health {
            damaged,
            leftover_messages,
            public: info.public,
            members: info.members,
        })
    }

    /// Delete leftovers of abandoned uploads found by `health`.
    pub async fn clean(&self) -> Result<usize> {
        let report = self.health().await?;
        self.remote
            .delete(self.channel, &report.leftover_messages)
            .await?;
        self.sync(true).await?;
        Ok(report.leftover_messages.len())
    }

    /// Upload, resuming after the last completed part. `progress` counts plaintext bytes.
    pub async fn upload(
        &self,
        job: &mut Upload,
        limiter: &Arc<Limiter>,
        progress: &Arc<AtomicU64>,
        mut checkpoint: impl FnMut(&Upload) -> Result<()> + Send,
    ) -> Result<()> {
        let meta = tokio::fs::metadata(&job.path).await?;
        if meta.len() != job.size || mtime_of(&meta) != job.mtime {
            // The source changed: start over with a new blob. Old parts become leftovers.
            job.size = meta.len();
            job.mtime = mtime_of(&meta);
            job.blob = crypto::random_id();
            job.done_parts = 0;
        }
        // A previous attempt may have committed without us hearing the reply, and
        // earlier parts may have been removed since (a full sync notices that).
        if job.started {
            self.sync(job.done_parts > 0).await?;
            let state = self.state.lock().expect("state lock");
            let stored = state.blobs.get(&job.blob);
            job.done_parts = (0..job.done_parts)
                .take_while(|i| stored.is_some_and(|parts| parts.contains_key(i)))
                .count() as u32;
        }
        job.started = true;
        checkpoint(job)?;
        let parts = u32::try_from(job.size.div_ceil(self.part_size))
            .map_err(|_| Error::Invalid("File is too large".into()))?;
        let file = FileMeta {
            id: job.id.clone(),
            par: job.parent.clone(),
            n: job.name.clone(),
            sz: job.size,
            mt: job.mtime,
            blob: job.blob.clone(),
            parts,
            rep: job.replace,
        };
        if self
            .state
            .lock()
            .expect("state lock")
            .nodes
            .get(&job.id)
            .is_some_and(|n| n.blob == job.blob)
        {
            progress.store(job.size, Ordering::Relaxed);
            return Ok(());
        }
        progress.store(
            (job.done_parts as u64 * self.part_size).min(job.size),
            Ordering::Relaxed,
        );
        for i in job.done_parts..parts {
            let offset = i as u64 * self.part_size;
            let len = self.part_size.min(job.size - offset);
            let salt = self.key.map(|_| crypto::random::<16>());
            let cipher = self
                .key
                .zip(salt)
                .map(|(k, s)| PartCipher::new(&k, &s, &job.blob, i));
            let stored = if cipher.is_some() {
                crypto::cipher_len(len)
            } else {
                len
            };
            let (tx, rx) = mpsc::channel(4);
            let (hash_tx, hash_rx) = oneshot::channel();
            let reader = tokio::spawn(read_part(
                job.path.clone(),
                offset,
                len,
                cipher,
                tx,
                hash_tx,
                limiter.clone(),
                progress.clone(),
            ));
            let part = PartMeta {
                blob: job.blob.clone(),
                i,
                sz: len,
                h: String::new(),
                salt: salt.map(|s| crypto::hex(&s)).unwrap_or_default(),
            };
            let single = (parts == 1).then(|| file.clone());
            let remote_name = remote_part_name(self.key.is_some(), &file.n, i, parts);
            let result = self
                .upload_part(part, single, remote_name, stored, rx, hash_rx)
                .await;
            let read = reader.await.map_err(|e| Error::Other(e.to_string()))?;
            // A read error explains the failed upload better than the upload does.
            read?;
            result?;
            job.done_parts = i + 1;
            job.clear_part_resume();
            checkpoint(job)?;
        }
        let meta = tokio::fs::metadata(&job.path).await?;
        if meta.len() != job.size || mtime_of(&meta) != job.mtime {
            return Err(Error::Network(
                "The file changed while uploading; retrying".into(),
            ));
        }
        if parts != 1 {
            self.apply(vec![Op::Commit(file)]).await?;
        }
        Ok(())
    }

    /// The caption carries the plaintext hash, so it is delivered to the backend
    /// once the reader has seen every byte.
    async fn upload_part(
        &self,
        mut part: PartMeta,
        file: Option<FileMeta>,
        remote_name: String,
        stored: u64,
        data: mpsc::Receiver<Vec<u8>>,
        hash: oneshot::Receiver<String>,
    ) -> Result<()> {
        let (caption_tx, caption_rx) = oneshot::channel();
        let mut text = String::new();
        let caption = async {
            let Ok(h) = hash.await else { return Ok(()) };
            part.h = h;
            let record = match file {
                Some(file) => Record::File { file, part },
                None => Record::Part(part),
            };
            text = record.encode(self.key.as_ref())?;
            let _ = caption_tx.send(text.clone());
            Ok::<_, Error>(())
        };
        let send = self
            .remote
            .upload(self.channel, caption_rx, &remote_name, stored, data);
        let (caption, sent) = tokio::join!(caption, send);
        caption?;
        self.record(sent?, text, Some((stored, remote_name)))
    }

    /// Decrypted bytes of one transfer chunk of a part.
    fn chunk_fetcher(&self, loc: &PartLoc) -> Result<Arc<Fetcher>> {
        let cipher = match self.key {
            Some(k) if !loc.raw => Some(PartCipher::new(
                &k,
                &crypto::unhex(&loc.meta.salt)?,
                &loc.meta.blob,
                loc.meta.i,
            )),
            _ => None,
        };
        Ok(Arc::new(Fetcher {
            remote: self.remote.clone(),
            channel: self.channel,
            msg: loc.msg,
            size: loc.meta.sz,
            cipher,
        }))
    }

    fn file_parts(&self, blob: &str, count: u32) -> Result<Vec<PartLoc>> {
        self.state
            .lock()
            .expect("state lock")
            .parts(blob, count)
            .ok_or_else(|| Error::Corrupt("part of this file is missing from the channel".into()))
    }

    /// Read a byte range of a file, for previews and streaming.
    pub async fn read_range(&self, node: &Node, start: u64, max: usize) -> Result<Vec<u8>> {
        if start >= node.size {
            return Ok(Vec::new());
        }
        let mut offset = 0;
        for loc in self.file_parts(&node.blob, node.parts)? {
            if start < offset + loc.meta.sz {
                let fetcher = self.chunk_fetcher(&loc)?;
                let within = start - offset;
                let index = within / fetcher.chunk_plain();
                let data = fetcher.fetch(index).await?;
                let skip = (within - index * fetcher.chunk_plain()) as usize;
                return Ok(data
                    .get(skip..)
                    .unwrap_or_default()
                    .iter()
                    .take(max)
                    .copied()
                    .collect());
            }
            offset += loc.meta.sz;
        }
        Err(Error::Corrupt("file is shorter than recorded".into()))
    }

    /// Download to `dest` via a temporary file, resuming it if present, and
    /// verify every part's hash before the file appears.
    pub async fn download(
        &self,
        node: &Node,
        dest: &Path,
        limiter: &Arc<Limiter>,
        progress: &Arc<AtomicU64>,
    ) -> Result<()> {
        let parts = self.file_parts(&node.blob, node.parts)?;
        if let Some(dir) = dest.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        // The blob is part of the name, so a newer version never resumes an older one.
        let temp = PathBuf::from(format!("{}.{}.stwpart", dest.display(), node.blob));
        let mut file = tokio::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&temp)
            .await?;
        let mut have = file.metadata().await?.len();
        if have > node.size {
            have = 0;
        }
        let mut base = 0;
        for loc in &parts {
            let len = loc.meta.sz;
            let fetcher = self.chunk_fetcher(loc)?;
            let chunk_plain = fetcher.chunk_plain();
            let mut hasher = Sha256::new();
            // Re-hash what is already on disk, then continue at a chunk boundary.
            let present = have.saturating_sub(base).min(len);
            let first = if present == len {
                len.div_ceil(chunk_plain)
            } else {
                present / chunk_plain
            };
            let resume = (first * chunk_plain).min(len);
            file.seek(std::io::SeekFrom::Start(base)).await?;
            let mut left = resume;
            let mut buf = vec![0; CHUNK];
            while left > 0 {
                let n = left.min(CHUNK as u64) as usize;
                file.read_exact(&mut buf[..n]).await?;
                hasher.update(&buf[..n]);
                left -= n as u64;
            }
            progress.store(base + resume, Ordering::Relaxed);
            if resume < len {
                file.set_len(base + resume).await?;
                let total = len.div_ceil(chunk_plain);
                let mut pending = VecDeque::new();
                let mut next = first;
                while next < total || !pending.is_empty() {
                    while next < total && pending.len() < PARALLEL_DOWNLOADS {
                        let f = fetcher.clone();
                        let limiter = limiter.clone();
                        let index = next;
                        pending.push_back(AbortOnDrop(tokio::spawn(async move {
                            limiter.take(CHUNK).await;
                            f.fetch(index).await
                        })));
                        next += 1;
                    }
                    let mut task = pending.pop_front().expect("just filled");
                    let data = (&mut task.0)
                        .await
                        .map_err(|e| Error::Other(e.to_string()))??;
                    hasher.update(&data);
                    file.write_all(&data).await?;
                    file.flush().await?;
                    progress.fetch_add(data.len() as u64, Ordering::Relaxed);
                }
            }
            if !loc.raw && crypto::hex(&hasher.finalize()) != loc.meta.h {
                file.set_len(base).await?;
                return Err(Error::Corrupt(
                    "downloaded data does not match its checksum".into(),
                ));
            }
            base += len;
        }
        file.set_len(base).await?;
        file.sync_all().await?;
        if base != node.size {
            return Err(Error::Corrupt("downloaded size does not match".into()));
        }
        drop(file);
        tokio::fs::rename(&temp, dest).await?;
        Ok(())
    }
}

/// Stops an in-flight chunk when a transfer is paused or cancelled.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Fetcher {
    remote: Arc<dyn Remote>,
    channel: i64,
    msg: i32,
    size: u64,
    cipher: Option<PartCipher>,
}

impl Fetcher {
    /// Plaintext bytes covered by one transfer chunk.
    fn chunk_plain(&self) -> u64 {
        if self.cipher.is_some() {
            (CHUNK / SEG_CIPHER * SEG_PLAIN) as u64
        } else {
            CHUNK as u64
        }
    }

    async fn fetch(&self, index: u64) -> Result<Vec<u8>> {
        let data = self
            .remote
            .download_chunk(self.channel, self.msg, index * CHUNK as u64)
            .await?;
        let Some(cipher) = &self.cipher else {
            let want = (CHUNK as u64).min(self.size.saturating_sub(index * CHUNK as u64));
            return if data.len() as u64 == want {
                Ok(data)
            } else {
                Err(Error::Corrupt("stored data has the wrong length".into()))
            };
        };
        let per_chunk = (CHUNK / SEG_CIPHER) as u64;
        let total = crypto::segments(self.size);
        let want = per_chunk.min(total.saturating_sub(index * per_chunk));
        if data.len().div_ceil(SEG_CIPHER) as u64 != want {
            return Err(Error::Corrupt("stored data has the wrong length".into()));
        }
        let mut out = Vec::with_capacity(data.len());
        for (j, segment) in data.chunks(SEG_CIPHER).enumerate() {
            let seg = index * per_chunk + j as u64;
            out.extend(cipher.decrypt(seg, seg + 1 == total, segment)?);
        }
        Ok(out)
    }
}

/// Read one part sequentially: hash the plaintext, encrypt, emit transfer chunks.
#[allow(clippy::too_many_arguments)]
async fn read_part(
    path: PathBuf,
    offset: u64,
    len: u64,
    cipher: Option<PartCipher>,
    out: mpsc::Sender<Vec<u8>>,
    hash: oneshot::Sender<String>,
    limiter: Arc<Limiter>,
    progress: Arc<AtomicU64>,
) -> Result<()> {
    let mut file = tokio::fs::File::open(path).await?;
    file.seek(std::io::SeekFrom::Start(offset)).await?;
    let mut hasher = Sha256::new();
    let step = if cipher.is_some() { SEG_PLAIN } else { CHUNK };
    let total = crypto::segments(len);
    let mut chunk = Vec::with_capacity(CHUNK);
    let (mut left, mut segment, mut unsent) = (len, 0u64, 0u64);
    let mut hash = Some(hash);
    while left > 0 {
        let n = left.min(step as u64) as usize;
        let mut buf = vec![0; n];
        file.read_exact(&mut buf)
            .await
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::UnexpectedEof => {
                    Error::Network("The file changed while uploading".into())
                }
                _ => e.into(),
            })?;
        hasher.update(&buf);
        left -= n as u64;
        unsent += n as u64;
        match &cipher {
            Some(c) => chunk.extend(c.encrypt(segment, segment + 1 == total, &buf)),
            None => chunk.extend(buf),
        }
        segment += 1;
        if left == 0
            && let Some(tx) = hash.take()
        {
            let _ = tx.send(crypto::hex(&hasher.clone().finalize()));
        }
        if chunk.len() >= CHUNK || left == 0 {
            limiter.take(chunk.len()).await;
            if out
                .send(std::mem::replace(&mut chunk, Vec::with_capacity(CHUNK)))
                .await
                .is_err()
            {
                // The upload failed; its error is reported by the caller.
                return Ok(());
            }
            progress.fetch_add(std::mem::take(&mut unsent), Ordering::Relaxed);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotate_descriptor_rejects_unencrypted_and_short_passwords() {
        let (plain, _, _) = new_descriptor("Docs", None).unwrap();
        let master = crypto::random::<32>();
        assert!(rotate_descriptor(&plain, &master, "new long password", false).is_err());

        let (enc, key, _) = new_descriptor("Vault", Some("initial password")).unwrap();
        assert!(rotate_descriptor(&enc, &key.unwrap(), "short", false).is_err());
    }

    #[test]
    fn rotate_descriptor_updates_password_and_preserves_recovery_key() {
        let (d, key, recovery) = new_descriptor("Vault", Some("old password 123")).unwrap();
        let master = key.unwrap();
        let recovery = recovery.unwrap();

        let (updated, rotated) = rotate_descriptor(&d, &master, "new password 456", false).unwrap();
        assert!(rotated.is_none());
        assert_eq!(updated.drive, d.drive);
        assert_eq!(
            updated.enc.as_ref().unwrap().sealed_name,
            d.enc.as_ref().unwrap().sealed_name
        );
        assert!(unlock(&updated, "old password 123").is_err());
        assert_eq!(unlock(&updated, "new password 456").unwrap(), master);
        assert_eq!(unlock(&updated, &recovery).unwrap(), master);
    }

    #[test]
    fn rotate_descriptor_rotates_recovery_key_when_requested() {
        let (d, key, old_recovery) = new_descriptor("Vault", Some("old password 123")).unwrap();
        let master = key.unwrap();
        let old_recovery = old_recovery.unwrap();

        let (updated, new_recovery) =
            rotate_descriptor(&d, &master, "new password 456", true).unwrap();
        let new_recovery = new_recovery.unwrap();
        assert_ne!(new_recovery, old_recovery);
        assert!(unlock(&updated, "old password 123").is_err());
        assert!(unlock(&updated, &old_recovery).is_err());
        assert_eq!(unlock(&updated, "new password 456").unwrap(), master);
        assert_eq!(unlock(&updated, &new_recovery).unwrap(), master);
    }

    #[test]
    fn remote_part_name_hides_encrypted_and_preserves_unencrypted_names() {
        assert_eq!(remote_part_name(true, "secret.pdf", 0, 1), "part.bin");
        assert_eq!(remote_part_name(true, "movie.mp4", 2, 5), "part.bin");
        assert_eq!(remote_part_name(false, "report.pdf", 0, 1), "report.pdf");
        assert_eq!(
            remote_part_name(false, "movie.mp4", 0, 3),
            "movie.mp4.part001"
        );
        assert_eq!(
            remote_part_name(false, "movie.mp4", 2, 3),
            "movie.mp4.part003"
        );
    }

    #[test]
    fn upload_intra_part_resume_tracks_file_id_salt_and_chunk_offset() {
        let mut up = Upload {
            path: PathBuf::from("big.bin"),
            parent: String::new(),
            name: "big.bin".into(),
            id: "id1".into(),
            blob: "blob1".into(),
            size: 64 * 1024 * 1024,
            mtime: 1,
            replace: false,
            done_parts: 0,
            started: true,
            part_file_id: None,
            part_salt: String::new(),
            part_done_chunks: 0,
        };
        assert_eq!(up.resume_offset_bytes(CHUNK as u64), 0);

        up.begin_part_resume(4242, "deadbeef".into());
        assert_eq!(up.part_file_id, Some(4242));
        assert_eq!(up.part_salt, "deadbeef");

        up.advance_part_chunk(5);
        up.advance_part_chunk(3); // never moves backwards
        assert_eq!(up.part_done_chunks, 5);
        assert_eq!(up.resume_offset_bytes(CHUNK as u64), 5 * CHUNK as u64);

        let json = serde_json::to_string(&up).unwrap();
        let decoded: Upload = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.part_file_id, Some(4242));
        assert_eq!(decoded.part_salt, "deadbeef");
        assert_eq!(decoded.part_done_chunks, 5);

        up.clear_part_resume();
        assert_eq!(up.part_file_id, None);
        assert!(up.part_salt.is_empty());
        assert_eq!(up.part_done_chunks, 0);
    }
}
