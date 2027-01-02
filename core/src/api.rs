//! JSON command interface shared by the app (over FFI) and the CLI.
use crate::engine::{Drive, Upload, new_descriptor, now, unlock};
use crate::format::{Descriptor, Op};
use crate::index::{Node, State};
use crate::media::MediaServer;
use crate::remote::{
    Remote,
    local::LocalRemote,
    telegram::{LoginStep, SavedSession, TelegramRemote},
};
use crate::transfer::{Job, Queue};
use crate::webdav::WebDavServer;
use crate::{Error, Result, crypto, names, share};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default, rename_all = "camelCase")]
struct Settings {
    max_upload_kbps: u64,
    max_download_kbps: u64,
    concurrency: u32,
    download_dir: String,
    proxy: String,
    cache_limit_mb: u64,
    share_server: String,
    skip_duplicates: bool,
}

#[derive(Serialize, Deserialize, Clone)]
struct AccountMeta {
    id: String,
    name: String,
    demo: bool,
    #[serde(default)]
    signed_in: bool,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Backup {
    id: String,
    account: String,
    channel: i64,
    path: PathBuf,
    parent: String,
    #[serde(default)]
    excludes: Vec<String>,
    #[serde(default)]
    require_wifi: bool,
    #[serde(default)]
    require_charging: bool,
    #[serde(default)]
    every_minutes: u64,
    #[serde(default)]
    last_run: i64,
    #[serde(default)]
    last_error: String,
}

/// Secrets and per-account records, all sealed with the device key.
#[derive(Serialize, Deserialize, Default)]
struct Vault {
    session: Option<SavedSession>,
    /// Keys of drives the user chose to keep unlocked on this device.
    keys: HashMap<i64, String>,
    offline: HashMap<i64, Vec<String>>,
    shares: Vec<share::Share>,
    /// Files opened for editing: path -> (channel, node, modified time).
    opened: HashMap<PathBuf, (i64, String, i64)>,
}

struct Account {
    meta: Mutex<AccountMeta>,
    dir: PathBuf,
    remote: Arc<dyn Remote>,
    telegram: Option<Arc<TelegramRemote>>,
    vault: Mutex<Vault>,
    drives: Mutex<HashMap<i64, Arc<Drive>>>,
}

type Accounts = Arc<Mutex<HashMap<String, Arc<Account>>>>;

pub struct App {
    root: PathBuf,
    key: [u8; 32],
    settings: Mutex<Settings>,
    accounts: Accounts,
    queue: Arc<Queue>,
    media: MediaServer,
    webdav: WebDavServer,
    update_progress: Arc<crate::update::DownloadProgress>,
    backups: Mutex<Vec<Backup>>,
    undo: Mutex<Vec<(String, i64, Vec<Op>)>>,
    _lock: std::fs::File,
}

fn str_of<'a>(p: &'a Value, key: &str) -> Result<&'a str> {
    p[key]
        .as_str()
        .ok_or_else(|| Error::Invalid(format!("missing '{key}'")))
}

fn ids_of(p: &Value) -> Result<Vec<String>> {
    serde_json::from_value(p["ids"].clone()).map_err(|_| Error::Invalid("missing 'ids'".into()))
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(tmp, path)?;
    Ok(())
}

impl Account {
    fn load(
        dir: PathBuf,
        key: &[u8; 32],
        demo_cloud: &Path,
        meta: AccountMeta,
        proxy: &str,
    ) -> Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let vault: Vault = match std::fs::read(dir.join("vault.bin")) {
            Ok(sealed) => serde_json::from_slice(
                &crypto::open(key, b"stowage/vault", &sealed).map_err(|_| {
                    Error::Corrupt("this device's key no longer opens the saved account".into())
                })?,
            )?,
            Err(_) => Vault::default(),
        };
        let (remote, telegram): (Arc<dyn Remote>, _) = if meta.demo {
            (Arc::new(LocalRemote::new(demo_cloud)?), None)
        } else {
            let saved = vault
                .session
                .as_ref()
                .map(|s| serde_json::from_value(serde_json::to_value(s)?))
                .transpose()?;
            let tg = Arc::new(TelegramRemote::connect(saved, Some(proxy.to_string()))?);
            (tg.clone(), Some(tg))
        };
        Ok(Self {
            meta: Mutex::new(meta),
            dir,
            remote,
            telegram,
            vault: Mutex::new(vault),
            drives: Default::default(),
        })
    }

    fn save(&self, key: &[u8; 32]) -> Result<()> {
        let mut vault = self.vault.lock().expect("vault lock");
        if let Some(tg) = &self.telegram {
            vault.session = Some(tg.save()?);
        }
        let sealed = crypto::seal(key, b"stowage/vault", &serde_json::to_vec(&*vault)?);
        write_atomic(&self.dir.join("vault.bin"), &sealed)?;
        let meta = self.meta.lock().expect("meta lock").clone();
        write_atomic(&self.dir.join("account.json"), &serde_json::to_vec(&meta)?)
    }

    /// Drive descriptors remembered for offline start.
    fn known_drives(&self) -> Vec<(i64, Descriptor)> {
        std::fs::read(self.dir.join("drives.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<(i64, String)>>(&b).ok())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(c, d)| Some((c, Descriptor::decode(&d).ok()?)))
            .collect()
    }

    fn remember_drives(&self, drives: &[(i64, Descriptor)]) -> Result<()> {
        let list: Vec<(i64, String)> = drives.iter().map(|(c, d)| (*c, d.encode())).collect();
        write_atomic(&self.dir.join("drives.json"), &serde_json::to_vec(&list)?)
    }

    fn open_drive(&self, channel: i64, key: Option<crypto::MasterKey>) -> Result<Arc<Drive>> {
        if let Some(d) = self.drives.lock().expect("drives lock").get(&channel) {
            return Ok(d.clone());
        }
        let descriptor = self
            .known_drives()
            .into_iter()
            .find(|(c, _)| *c == channel)
            .ok_or_else(|| Error::NotFound("drive".into()))?
            .1;
        let key = key.or_else(|| {
            let vault = self.vault.lock().expect("vault lock");
            vault
                .keys
                .get(&channel)
                .and_then(|h| crypto::unhex(h).ok()?.try_into().ok())
        });
        let drive = Arc::new(Drive::open(
            self.remote.clone(),
            channel,
            descriptor,
            key,
            self.dir.join("cache.db"),
        )?);
        self.drives
            .lock()
            .expect("drives lock")
            .insert(channel, drive.clone());
        Ok(drive)
    }
}

fn entry(state: &State, n: &Node, offline: &[String]) -> Value {
    let damaged = !n.dir && state.parts(&n.blob, n.parts).is_none();
    let mut path = Vec::new();
    let mut cur = n.parent.as_str();
    while let Some(p) = state.nodes.get(cur) {
        path.push(p.name.clone());
        cur = &p.parent;
        if path.len() > 64 {
            break;
        }
    }
    path.reverse();
    let mut v = serde_json::to_value(n).unwrap_or_default();
    v["path"] = json!(path.join("/"));
    v["damaged"] = json!(damaged);
    v["offline"] = json!(offline.contains(&n.id));
    v
}

fn category(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "bmp" | "svg" | "avif" => "images",
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "m4v" | "wmv" | "flv" => "videos",
        "mp3" | "m4a" | "flac" | "wav" | "ogg" | "opus" | "aac" => "audio",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "txt" | "md"
        | "epub" | "csv" => "documents",
        "zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "bz2" => "archives",
        _ => "other",
    }
}

/// Read-only listing of POSIX ustar `.tar` archive entries (never extracts).
fn list_tar_entries(mut reader: impl std::io::Read, max_entries: usize) -> Result<Value> {
    use std::io::Read;
    let mut entries = Vec::new();
    let mut header = [0u8; 512];
    while entries.len() < max_entries {
        let mut read = 0;
        while read < 512 {
            let n = reader.read(&mut header[read..])?;
            if n == 0 {
                return Ok(json!({"type": "archive", "entries": entries}));
            }
            read += n;
        }
        if header.iter().all(|&b| b == 0) {
            break;
        }
        let name_end = header[..100].iter().position(|&b| b == 0).unwrap_or(100);
        let name = String::from_utf8_lossy(&header[..name_end]).into_owned();
        let size_str = std::str::from_utf8(&header[124..136])
            .unwrap_or("")
            .trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
        let size = u64::from_str_radix(size_str, 8).unwrap_or(0);
        let typeflag = header[156];
        let is_dir = typeflag == b'5' || name.ends_with('/');
        if !name.is_empty() {
            entries.push(json!({"name": name, "size": size, "dir": is_dir}));
        }
        let skip = size.div_ceil(512) * 512;
        if skip > 0 {
            let skipped = std::io::copy(&mut (&mut reader).take(skip), &mut std::io::sink())?;
            if skipped < skip {
                break;
            }
        }
    }
    Ok(json!({"type": "archive", "entries": entries}))
}

/// Stream a file's SHA-256 hex digest in constant memory.
fn sha256_file_hex(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(crypto::hex(&hasher.finalize()))
}

/// Remove `staging/<id>/` subdirectories not referenced by any queued/active upload.
fn prune_unused_staging(account_dir: &Path, active_paths: &[PathBuf]) {
    let staging_root = account_dir.join("staging");
    let Ok(entries) = std::fs::read_dir(&staging_root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && !active_paths.iter().any(|p| p.starts_with(&path)) {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

/// Text preview of zip-based formats; nothing is executed or rendered as markup.
fn extract_text(path: &Path, name: &str) -> Result<Value> {
    use std::io::Read;
    const LIMIT: u64 = 2 * 1024 * 1024;
    let bad = |_| Error::Corrupt("this archive could not be read".into());
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path)?).map_err(bad)?;
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let wanted: fn(&str) -> bool = match ext.as_str() {
        "docx" => |n| n == "word/document.xml",
        "xlsx" => |n| n == "xl/sharedStrings.xml",
        "pptx" => |n| n.starts_with("ppt/slides/slide") && n.ends_with(".xml"),
        "odt" | "ods" | "odp" => |n| n == "content.xml",
        "epub" => |n| n.ends_with(".xhtml") || n.ends_with(".html") || n.ends_with(".htm"),
        _ => {
            let files: Vec<Value> = (0..zip.len().min(2000))
                .filter_map(|i| {
                    let f = zip.by_index_raw(i).ok()?;
                    Some(json!({"name": f.name(), "size": f.size()}))
                })
                .collect();
            return Ok(json!({"type": "archive", "entries": files}));
        }
    };
    let mut parts: Vec<String> = zip
        .file_names()
        .filter(|n| wanted(n))
        .map(str::to_string)
        .collect();
    parts.sort_by_key(|n| (n.len(), n.clone()));
    let mut text = String::new();
    for part in parts {
        let mut raw = Vec::new();
        zip.by_name(&part)
            .map_err(bad)?
            .take(LIMIT)
            .read_to_end(&mut raw)?;
        let mut in_tag = false;
        let mut tag = String::new();
        for c in String::from_utf8_lossy(&raw).chars() {
            match c {
                '<' => {
                    in_tag = true;
                    tag.clear();
                }
                '>' => {
                    in_tag = false;
                    // Paragraph, row and cell boundaries become line breaks.
                    let t = tag.trim_start_matches('/').split(' ').next().unwrap_or("");
                    let block = matches!(
                        t,
                        "w:p"
                            | "a:p"
                            | "text:p"
                            | "text:h"
                            | "si"
                            | "p"
                            | "div"
                            | "li"
                            | "br"
                            | "h1"
                            | "h2"
                            | "h3"
                    );
                    if block && !text.ends_with('\n') && !text.is_empty() {
                        text.push('\n');
                    }
                }
                _ if in_tag => tag.push(c),
                _ => text.push(c),
            }
        }
        if text.len() as u64 > LIMIT {
            break;
        }
    }
    let text = text
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    Ok(json!({"type": "text", "text": text.trim()}))
}

fn excluded(name: &str, patterns: &[String]) -> bool {
    let name = name.to_lowercase();
    patterns
        .iter()
        .map(|p| p.trim().to_lowercase())
        .filter(|p| !p.is_empty())
        .any(|p| match (p.strip_prefix('*'), p.strip_suffix('*')) {
            (Some(rest), _) => name.ends_with(rest),
            (_, Some(rest)) => name.starts_with(rest),
            _ => name == p,
        })
}

impl App {
    pub async fn init(root: PathBuf, key: [u8; 32]) -> Result<Arc<App>> {
        std::fs::create_dir_all(root.join("accounts"))?;
        // One process per data directory, so two instances cannot race on the queue.
        let lock = std::fs::File::create(root.join("lock"))?;
        lock.try_lock().map_err(|_| {
            Error::Invalid("The app is already running with this data folder".into())
        })?;
        let settings: Settings = std::fs::read(root.join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let accounts: Accounts = Default::default();
        let lookup = accounts.clone();
        let queue = Queue::open(
            &root.join("queue.db"),
            key,
            Arc::new(move |account: &str, channel| {
                let account = lookup
                    .lock()
                    .expect("accounts lock")
                    .get(account)
                    .cloned()?;
                if !account.meta.lock().expect("meta lock").signed_in {
                    return None;
                }
                account.open_drive(channel, None).ok()
            }),
        )?;
        let backups = std::fs::read(root.join("backups.bin"))
            .ok()
            .and_then(|b| {
                serde_json::from_slice(&crypto::open(&key, b"stowage/backups", &b).ok()?).ok()
            })
            .unwrap_or_default();
        let (webdav, mut webdav_rx) = WebDavServer::start().await?;
        let app = Arc::new(App {
            root,
            key,
            settings: Mutex::new(settings),
            accounts,
            queue,
            media: MediaServer::start().await?,
            webdav,
            update_progress: Arc::new(crate::update::DownloadProgress::default()),
            backups: Mutex::new(backups),
            undo: Default::default(),
            _lock: lock,
        });
        let app_for_dav = app.clone();
        tokio::spawn(async move {
            while let Some(up) = webdav_rx.recv().await {
                let queued = async {
                    let account = app_for_dav
                        .accounts
                        .lock()
                        .expect("accounts lock")
                        .get(&up.account)
                        .cloned()
                        .ok_or_else(|| Error::NotFound("account".into()))?;
                    let drive = account.open_drive(up.channel, None)?;
                    app_for_dav
                        .enqueue_upload(
                            &up.account,
                            &drive,
                            &up.parent,
                            std::slice::from_ref(&up.path),
                            "replace",
                            &[],
                        )
                        .await
                }
                .await;
                if queued.is_err() {
                    let _ = std::fs::remove_dir_all(&up.staging_dir);
                }
            }
        });
        app.apply_settings();
        for dir in std::fs::read_dir(app.root.join("accounts"))?.flatten() {
            let Ok(raw) = std::fs::read(dir.path().join("account.json")) else {
                continue;
            };
            let meta: AccountMeta = serde_json::from_slice(&raw)?;
            let id = meta.id.clone();
            match app.load_account(meta) {
                Ok(a) => {
                    app.accounts.lock().expect("accounts lock").insert(id, a);
                }
                Err(e) => eprintln!("could not load an account: {}", e.code()),
            }
        }
        let weak = Arc::downgrade(&app);
        tokio::spawn(async move {
            while let Some(app) = weak.upgrade() {
                if let Err(e) = app.queue.tick() {
                    eprintln!("queue: {}", e.code());
                }
                drop(app);
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        });
        Ok(app)
    }

    fn load_account(&self, meta: AccountMeta) -> Result<Arc<Account>> {
        let demo_cloud = std::env::var_os("STOWAGE_DEMO_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| self.root.join("demo-cloud"));
        let proxy = self.settings.lock().expect("settings lock").proxy.clone();
        let dir = self.root.join("accounts").join(&meta.id);
        Ok(Arc::new(Account::load(
            dir,
            &self.key,
            &demo_cloud,
            meta,
            &proxy,
        )?))
    }

    fn apply_settings(&self) {
        let s = self.settings.lock().expect("settings lock");
        self.queue
            .up
            .bytes_per_sec
            .store(s.max_upload_kbps * 1024, Ordering::Relaxed);
        self.queue
            .down
            .bytes_per_sec
            .store(s.max_download_kbps * 1024, Ordering::Relaxed);
        self.queue.concurrency.store(
            if s.concurrency == 0 {
                3
            } else {
                s.concurrency.min(8)
            },
            Ordering::Relaxed,
        );
    }

    fn account(&self, p: &Value) -> Result<Arc<Account>> {
        self.accounts
            .lock()
            .expect("accounts lock")
            .get(str_of(p, "account")?)
            .cloned()
            .ok_or_else(|| Error::NotFound("account".into()))
    }

    fn drive(&self, p: &Value) -> Result<(Arc<Account>, Arc<Drive>)> {
        let account = self.account(p)?;
        let channel = p["channel"]
            .as_i64()
            .ok_or_else(|| Error::Invalid("missing 'channel'".into()))?;
        let drive = account.open_drive(channel, None)?;
        Ok((account, drive))
    }

    fn download_dir(&self) -> PathBuf {
        let set = self
            .settings
            .lock()
            .expect("settings lock")
            .download_dir
            .clone();
        if set.is_empty() {
            self.root.join("downloads")
        } else {
            set.into()
        }
    }

    fn save_backups(&self) -> Result<()> {
        let list = serde_json::to_vec(&*self.backups.lock().expect("backup lock"))?;
        write_atomic(
            &self.root.join("backups.bin"),
            &crypto::seal(&self.key, b"stowage/backups", &list),
        )
    }

    fn login_result(&self, account: &Account, step: LoginStep) -> Result<Value> {
        let value = match step {
            LoginStep::Done(name) => {
                {
                    let mut meta = account.meta.lock().expect("meta lock");
                    meta.signed_in = true;
                    meta.name = name.clone();
                }
                json!({"step": "done", "name": name})
            }
            LoginStep::CodeSent => json!({"step": "code"}),
            LoginStep::PasswordNeeded(hint) => json!({"step": "password", "hint": hint}),
            LoginStep::Qr(url) => json!({"step": "qr", "url": url}),
        };
        account.save(&self.key)?;
        Ok(value)
    }

    /// Queue files and folders, recreating the folder structure in the drive.
    async fn enqueue_upload(
        &self,
        account: &str,
        drive: &Drive,
        parent: &str,
        paths: &[PathBuf],
        conflict: &str,
        excludes: &[String],
    ) -> Result<Value> {
        drive.sync(false).await.ok();
        let mut stack: Vec<(PathBuf, String)> = paths
            .iter()
            .map(|p| (p.clone(), parent.to_string()))
            .collect();
        let mut jobs = Vec::new();
        let (mut skipped, mut unreadable, mut duplicates) = (0, 0, 0);
        let skip_duplicates = self.settings.lock().expect("settings lock").skip_duplicates;
        while let Some((path, parent)) = stack.pop() {
            // Symlinks are not followed: they can loop or leave the chosen folder.
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                unreadable += 1;
                continue;
            };
            let Some(name) = path
                .file_name()
                .map(|n| names::sanitize(&n.to_string_lossy()))
            else {
                continue;
            };
            if excluded(&name, excludes) || meta.is_symlink() {
                skipped += 1;
                continue;
            }
            let existing = drive
                .state
                .lock()
                .expect("state lock")
                .child(&parent, &name)
                .cloned();
            if meta.is_dir() {
                let id = match existing {
                    Some(n) if n.dir => n.id,
                    _ => drive.mkdir(&parent, &name).await?,
                };
                for child in std::fs::read_dir(&path)?.flatten() {
                    stack.push((child.path(), id.clone()));
                }
                continue;
            }
            let mut job = Upload::new(&path, &parent, &name)?;
            match existing {
                Some(n) if !n.dir && conflict == "replace" => {
                    job.id = n.id;
                    job.replace = true;
                }
                Some(n)
                    if !n.dir
                        && (conflict == "skip"
                            || (conflict == "changed"
                                && n.size == job.size
                                && n.modified >= job.mtime)) =>
                {
                    skipped += 1;
                    continue;
                }
                Some(n) if !n.dir && conflict == "changed" => {
                    job.id = n.id;
                    job.replace = true;
                }
                _ => {}
            }
            if skip_duplicates
                && !job.replace
                && job.size > 0
                && job.size <= drive.part_size
                && let Ok(hash) = sha256_file_hex(&job.path)
            {
                let is_dup = drive
                    .state
                    .lock()
                    .expect("state lock")
                    .find_duplicate_blob(job.size, &hash)
                    .is_some();
                if is_dup {
                    duplicates += 1;
                    skipped += 1;
                    continue;
                }
            }
            let size = job.size;
            jobs.push((Job::Upload(job), size));
        }
        let queued = jobs.len();
        self.queue.add(account, drive.channel, jobs)?;
        Ok(json!({
            "queued": queued,
            "skipped": skipped,
            "duplicates": duplicates,
            "unreadable": unreadable
        }))
    }

    /// Queue downloads of items, keeping folder structure under `dest`.
    fn enqueue_download(
        &self,
        account: &str,
        drive: &Drive,
        ids: &[String],
        dest: &Path,
    ) -> Result<usize> {
        let mut jobs = Vec::new();
        {
            let state = drive.state.lock().expect("state lock");
            let mut used = std::collections::HashSet::new();
            let mut stack: Vec<(String, PathBuf)> = ids
                .iter()
                .map(|i| (i.clone(), dest.to_path_buf()))
                .collect();
            while let Some((id, dir)) = stack.pop() {
                let Some(n) = state.nodes.get(&id) else {
                    continue;
                };
                // Never overwrite an existing local file.
                let name = names::unique(&names::sanitize(&n.name), |c| {
                    !n.dir && (dir.join(c).exists() || used.contains(&dir.join(c)))
                });
                let target = dir.join(name);
                if n.dir {
                    std::fs::create_dir_all(&target)?;
                    for child in state
                        .nodes
                        .values()
                        .filter(|c| c.parent == id && !c.trashed)
                    {
                        stack.push((child.id.clone(), target.clone()));
                    }
                } else {
                    used.insert(target.clone());
                    jobs.push((
                        Job::Download {
                            node: n.id.clone(),
                            name: n.name.clone(),
                            dest: target,
                        },
                        n.size,
                    ));
                }
            }
        }
        let count = jobs.len();
        self.queue.add(account, drive.channel, jobs)?;
        Ok(count)
    }

    /// Ensure a verified local copy exists and return its path.
    async fn cached_copy(
        &self,
        account: &Account,
        drive: &Drive,
        node: &Node,
        kind: &str,
    ) -> Result<PathBuf> {
        let path = account
            .dir
            .join(kind)
            .join(&node.blob)
            .join(names::sanitize(&node.name));
        if !path.exists() {
            drive
                .download(node, &path, &self.queue.down, &Default::default())
                .await?;
        }
        Ok(path)
    }

    fn list(&self, account: &Account, drive: &Drive, p: &Value) -> Result<Value> {
        let view = p["view"].as_str().unwrap_or("files");
        let parent = p["parent"].as_str().unwrap_or("");
        let query = p["query"].as_str().unwrap_or("").trim();
        let kind = p["type"].as_str().unwrap_or("");
        let offline = account
            .vault
            .lock()
            .expect("vault lock")
            .offline
            .get(&drive.channel)
            .cloned()
            .unwrap_or_default();
        let mut state = drive.state.lock().expect("state lock");
        let matches: Option<Vec<String>> = if query.is_empty() {
            None
        } else {
            Some(state.search(query)?)
        };
        let mut items: Vec<&Node> = state
            .nodes
            .values()
            .filter(|n| {
                let trashed = state.in_trash(&n.id);
                if view == "trash" {
                    return n.trashed && matches.as_ref().is_none_or(|m| m.contains(&n.id));
                }
                if trashed || matches.as_ref().is_some_and(|m| !m.contains(&n.id)) {
                    return false;
                }
                if !kind.is_empty() && (n.dir || category(&n.name) != kind) {
                    return false;
                }
                match view {
                    "favorites" => n.favorite,
                    "recent" => !n.dir,
                    "hidden" => n.hidden,
                    "archived" => n.archived,
                    "offline" => offline.contains(&n.id),
                    "folders" => n.dir,
                    _ => {
                        !n.hidden
                            && !n.archived
                            && (matches.is_some() || !kind.is_empty() || n.parent == parent)
                    }
                }
            })
            .collect();
        let sort = if view == "recent" {
            "added"
        } else {
            p["sort"].as_str().unwrap_or("name")
        };
        let desc = if view == "recent" {
            true
        } else {
            p["desc"].as_bool().unwrap_or(false)
        };
        items.sort_by(|a, b| {
            let order = match sort {
                "size" => a.size.cmp(&b.size),
                "modified" => a.modified.cmp(&b.modified),
                "added" => a.added.cmp(&b.added),
                _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            };
            b.dir
                .cmp(&a.dir)
                .then(if desc { order.reverse() } else { order })
                .then(a.id.cmp(&b.id))
        });
        let total = items.len();
        let offset = p["offset"].as_u64().unwrap_or(0) as usize;
        let limit = if view == "recent" {
            100
        } else {
            p["limit"].as_u64().unwrap_or(2000) as usize
        };
        let page: Vec<Value> = items
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|n| entry(&state, n, &offline))
            .collect();
        let mut crumbs = Vec::new();
        let mut cur = parent;
        while let Some(n) = state.nodes.get(cur) {
            crumbs.push(json!({"id": n.id, "name": n.name}));
            cur = &n.parent;
            if crumbs.len() > 64 {
                break;
            }
        }
        crumbs.reverse();
        Ok(json!({"items": page, "total": total, "crumbs": crumbs, "revision": state.revision}))
    }

    /// Apply a reversible change and remember how to undo it.
    async fn change(&self, account: &str, drive: &Drive, ops: Vec<Op>) -> Result<Value> {
        let mut inverse = Vec::new();
        {
            let state = drive.state.lock().expect("state lock");
            for op in &ops {
                match op {
                    Op::Rename { id, .. } => {
                        inverse.extend(state.nodes.get(id).map(|n| Op::Rename {
                            id: id.clone(),
                            n: n.name.clone(),
                        }))
                    }
                    Op::Move { id, par } => {
                        if state.within(par, id) {
                            return Err(Error::Invalid(
                                "A folder cannot be moved into itself".into(),
                            ));
                        }
                        inverse.extend(state.nodes.get(id).map(|n| Op::Move {
                            id: id.clone(),
                            par: n.parent.clone(),
                        }));
                    }
                    Op::Trash { ids, on } => inverse.push(Op::Trash {
                        ids: ids.clone(),
                        on: !on,
                    }),
                    _ => {}
                }
            }
        }
        drive.apply(ops).await?;
        let can_undo = !inverse.is_empty();
        if can_undo {
            let mut undo = self.undo.lock().expect("undo lock");
            undo.push((account.to_string(), drive.channel, inverse));
            if undo.len() > 50 {
                undo.remove(0);
            }
        }
        Ok(json!({"canUndo": can_undo}))
    }

    pub async fn call(self: &Arc<Self>, p: &Value) -> Result<Value> {
        let result = self.execute(p).await;
        // A revoked or expired session sends the user back to sign-in.
        if matches!(result, Err(Error::SignedOut))
            && let Ok(account) = self.account(p)
        {
            account.meta.lock().expect("meta lock").signed_in = false;
            account.drives.lock().expect("drives lock").clear();
            self.media.revoke(None);
            account.vault.lock().expect("vault lock").session = None;
            let meta = account.meta.lock().expect("meta lock").clone();
            write_atomic(
                &account.dir.join("account.json"),
                &serde_json::to_vec(&meta)?,
            )?;
        }
        result
    }

    async fn execute(self: &Arc<Self>, p: &Value) -> Result<Value> {
        let cmd = str_of(p, "cmd")?;
        match cmd {
            "accounts.list" => {
                let accounts = self.accounts.lock().expect("accounts lock");
                let mut list: Vec<AccountMeta> = accounts
                    .values()
                    .map(|a| a.meta.lock().expect("meta lock").clone())
                    .collect();
                list.sort_by(|a, b| a.id.cmp(&b.id));
                Ok(serde_json::to_value(list)?)
            }
            "accounts.add" => {
                let demo = p["demo"].as_bool().unwrap_or(false);
                let meta = AccountMeta {
                    id: crypto::random_id(),
                    name: if demo {
                        "Demo (on this device only)".into()
                    } else {
                        "New account".into()
                    },
                    demo,
                    signed_in: demo,
                };
                let account = self.load_account(meta.clone())?;
                account.save(&self.key)?;
                self.accounts
                    .lock()
                    .expect("accounts lock")
                    .insert(meta.id.clone(), account);
                Ok(json!({"id": meta.id}))
            }
            "accounts.logout" => {
                let account = self.account(p)?;
                let id = str_of(p, "account")?;
                if let Some(tg) = &account.telegram {
                    // Offline logout still removes local secrets.
                    let _ = tg.sign_out().await;
                }
                account.meta.lock().expect("meta lock").signed_in = false;
                self.media.revoke(None);
                self.webdav.unmount(None);
                self.accounts.lock().expect("accounts lock").remove(id);
                if p["wipe"].as_bool().unwrap_or(false) {
                    self.queue.forget_account(id)?;
                    self.backups
                        .lock()
                        .expect("backup lock")
                        .retain(|b| b.account != id);
                    self.save_backups()?;
                    std::fs::remove_dir_all(&account.dir)?;
                } else {
                    // Keep the cache and queue, but no session or drive keys.
                    account.drives.lock().expect("drives lock").clear();
                    let mut vault = account.vault.lock().expect("vault lock");
                    vault.session = None;
                    vault.keys.clear();
                    let sealed =
                        crypto::seal(&self.key, b"stowage/vault", &serde_json::to_vec(&*vault)?);
                    write_atomic(&account.dir.join("vault.bin"), &sealed)?;
                    let meta = account.meta.lock().expect("meta lock").clone();
                    write_atomic(
                        &account.dir.join("account.json"),
                        &serde_json::to_vec(&meta)?,
                    )?;
                }
                Ok(Value::Null)
            }
            "login.phone" | "login.code" | "login.password" | "login.qr" => {
                let account = self.account(p)?;
                let tg = account
                    .telegram
                    .as_ref()
                    .ok_or_else(|| Error::Invalid("Demo accounts need no sign-in".into()))?;
                let step = match cmd {
                    "login.phone" => tg.send_code(str_of(p, "phone")?.trim()).await?,
                    "login.code" => tg.sign_in(str_of(p, "code")?.trim()).await?,
                    "login.password" => tg.password(str_of(p, "password")?).await?,
                    _ => tg.qr_poll().await?,
                };
                self.login_result(&account, step)
            }
            "drives.list" => {
                let account = self.account(p)?;
                let mut offline = false;
                let drives = match account.remote.list_drives().await {
                    Ok(channels) => {
                        let list: Vec<(i64, Descriptor)> = channels
                            .iter()
                            .filter_map(|c| Some((c.id, Descriptor::decode(&c.descriptor).ok()?)))
                            .collect();
                        account.remember_drives(&list)?;
                        account.save(&self.key)?;
                        list
                    }
                    Err(e) if e.is_transient() => {
                        offline = true;
                        account.known_drives()
                    }
                    Err(e) => return Err(e),
                };
                let mut out = Vec::new();
                for (channel, d) in drives {
                    let open = account.open_drive(channel, None).ok();
                    out.push(json!({
                        "channel": channel,
                        "name": open.as_ref().map(|d| d.name()),
                        "encrypted": d.enc.is_some(),
                        "locked": open.is_none(),
                    }));
                }
                Ok(json!({"drives": out, "offline": offline}))
            }
            "drives.create" => {
                let account = self.account(p)?;
                let password = p["password"].as_str().filter(|s| !s.is_empty());
                let name = str_of(p, "name")?;
                let (descriptor, key, recovery) = new_descriptor(name, password)?;
                let title = if key.is_some() {
                    format!("Stowage encrypted drive {}", &descriptor.drive[..6])
                } else {
                    format!("Stowage · {}", descriptor.name)
                };
                let channel = account
                    .remote
                    .create_drive(&title, &descriptor.encode())
                    .await?;
                let mut known = account.known_drives();
                known.push((channel, descriptor));
                account.remember_drives(&known)?;
                account.open_drive(channel, key)?;
                if let Some(k) = key {
                    account
                        .vault
                        .lock()
                        .expect("vault lock")
                        .keys
                        .insert(channel, crypto::hex(&k));
                }
                account.save(&self.key)?;
                Ok(json!({"channel": channel, "recoveryKey": recovery}))
            }
            "drives.unlock" => {
                let account = self.account(p)?;
                let channel = p["channel"]
                    .as_i64()
                    .ok_or_else(|| Error::Invalid("missing 'channel'".into()))?;
                let (_, mut descriptor) = account
                    .known_drives()
                    .into_iter()
                    .find(|(c, _)| *c == channel)
                    .ok_or_else(|| Error::NotFound("drive".into()))?;
                let secret = str_of(p, "secret")?;
                let key = match unlock(&descriptor, secret) {
                    Ok(k) => k,
                    Err(first_err) => {
                        // A password or recovery key may have been rotated on another device.
                        let latest =
                            account
                                .remote
                                .history(channel, 0)
                                .await
                                .ok()
                                .and_then(|msgs| {
                                    msgs.into_iter()
                                        .rev()
                                        .filter_map(|m| Descriptor::decode(&m.text).ok())
                                        .find(|d| d.drive == descriptor.drive)
                                });
                        let Some(updated) = latest else {
                            return Err(first_err);
                        };
                        let k = unlock(&updated, secret)?;
                        descriptor = updated;
                        let mut known = account.known_drives();
                        if let Some(entry) = known.iter_mut().find(|(c, _)| *c == channel) {
                            entry.1 = descriptor;
                        }
                        account.remember_drives(&known)?;
                        k
                    }
                };
                account.open_drive(channel, Some(key))?;
                if p["remember"].as_bool().unwrap_or(true) {
                    account
                        .vault
                        .lock()
                        .expect("vault lock")
                        .keys
                        .insert(channel, crypto::hex(&key));
                    account.save(&self.key)?;
                }
                Ok(Value::Null)
            }
            "drives.rotateKeys" => {
                let (account, drive) = self.drive(p)?;
                let new_password = str_of(p, "password")?;
                let rotate_recovery = p["rotateRecovery"].as_bool().unwrap_or(false);
                let (updated, recovery) = drive.rotate_keys(new_password, rotate_recovery).await?;
                let mut known = account.known_drives();
                if let Some(entry) = known.iter_mut().find(|(c, _)| *c == drive.channel) {
                    entry.1 = updated;
                } else {
                    known.push((drive.channel, updated));
                }
                account.remember_drives(&known)?;
                account.save(&self.key)?;
                Ok(json!({ "recoveryKey": recovery }))
            }
            "drives.lock" => {
                let (account, drive) = self.drive(p)?;
                account
                    .drives
                    .lock()
                    .expect("drives lock")
                    .remove(&drive.channel);
                account
                    .vault
                    .lock()
                    .expect("vault lock")
                    .keys
                    .remove(&drive.channel);
                account.save(&self.key)?;
                self.media.revoke(Some(drive.channel));
                self.webdav.unmount(Some(drive.channel));
                self.queue
                    .suspend_drive(str_of(p, "account")?, drive.channel)?;
                // Decrypted previews must not outlive the lock.
                let _ = std::fs::remove_dir_all(account.dir.join("cache"));
                Ok(Value::Null)
            }
            "drives.check" => {
                let (account, drive) = self.drive(p)?;
                let info = account.remote.channel_info(drive.channel).await?;
                Ok(json!({"exposed": info.public || info.members > 1}))
            }
            "sync" => {
                let (_, drive) = self.drive(p)?;
                drive.sync(p["full"].as_bool().unwrap_or(false)).await?;
                Ok(Value::Null)
            }
            "ls" => {
                let (account, drive) = self.drive(p)?;
                self.list(&account, &drive, p)
            }
            "mkdir" => {
                let (_, drive) = self.drive(p)?;
                let id = drive
                    .mkdir(p["parent"].as_str().unwrap_or(""), str_of(p, "name")?)
                    .await?;
                Ok(json!({"id": id}))
            }
            "rename" | "move" | "trash" | "restore" => {
                let (_, drive) = self.drive(p)?;
                let ops = match cmd {
                    "rename" => vec![Op::Rename {
                        id: str_of(p, "id")?.into(),
                        n: names::sanitize(str_of(p, "name")?),
                    }],
                    "move" => ids_of(p)?
                        .into_iter()
                        .map(|id| Op::Move {
                            id,
                            par: p["parent"].as_str().unwrap_or("").into(),
                        })
                        .collect(),
                    _ => vec![Op::Trash {
                        ids: ids_of(p)?,
                        on: cmd == "trash",
                    }],
                };
                self.change(str_of(p, "account")?, &drive, ops).await
            }
            "undo" => {
                let (_, drive) = self.drive(p)?;
                let account = str_of(p, "account")?;
                let ops = {
                    let mut undo = self.undo.lock().expect("undo lock");
                    let at = undo
                        .iter()
                        .rposition(|(a, c, _)| a == account && *c == drive.channel);
                    at.map(|i| undo.remove(i).2)
                        .ok_or_else(|| Error::Invalid("Nothing to undo".into()))?
                };
                drive.apply(ops).await?;
                Ok(Value::Null)
            }
            "copy" => {
                let (_, drive) = self.drive(p)?;
                drive
                    .copy(&ids_of(p)?, p["parent"].as_str().unwrap_or(""))
                    .await?;
                Ok(Value::Null)
            }
            "copyToDrive" => {
                // Re-encrypted as needed: download verified copies, then upload.
                let (account, from) = self.drive(p)?;
                let target = account.open_drive(
                    p["toChannel"]
                        .as_i64()
                        .ok_or_else(|| Error::Invalid("missing 'toChannel'".into()))?,
                    None,
                )?;
                let staging = account.dir.join("staging").join(crypto::random_id());
                std::fs::create_dir_all(&staging)?;
                let res: Result<Value> = async {
                    let mut paths = Vec::new();
                    let mut stack: Vec<(String, PathBuf)> = ids_of(p)?
                        .into_iter()
                        .map(|i| (i, staging.clone()))
                        .collect();
                    let top = stack.len();
                    while let Some((id, dir)) = stack.pop() {
                        let node = from.node(&id)?;
                        let path = dir.join(names::unique(&node.name, |c| dir.join(c).exists()));
                        if paths.len() < top && dir == staging {
                            paths.push(path.clone());
                        }
                        if node.dir {
                            std::fs::create_dir_all(&path)?;
                            let state = from.state.lock().expect("state lock");
                            stack.extend(
                                state
                                    .nodes
                                    .values()
                                    .filter(|c| c.parent == id && !c.trashed)
                                    .map(|c| (c.id.clone(), path.clone())),
                            );
                        } else {
                            from.download(&node, &path, &self.queue.down, &Default::default())
                                .await?;
                        }
                    }
                    self.enqueue_upload(
                        str_of(p, "account")?,
                        &target,
                        p["toParent"].as_str().unwrap_or(""),
                        &paths,
                        "keep_both",
                        &[],
                    )
                    .await
                }
                .await;
                if res.is_err() {
                    let _ = std::fs::remove_dir_all(&staging);
                }
                res
            }
            "delete" | "emptyTrash" => {
                let (_, drive) = self.drive(p)?;
                let ids = if cmd == "delete" {
                    ids_of(p)?
                } else {
                    let state = drive.state.lock().expect("state lock");
                    state
                        .nodes
                        .values()
                        .filter(|n| n.trashed)
                        .map(|n| n.id.clone())
                        .collect()
                };
                if !ids.is_empty() {
                    drive.delete_forever(ids).await?;
                }
                Ok(Value::Null)
            }
            "flags" => {
                let (_, drive) = self.drive(p)?;
                drive
                    .apply(vec![Op::Flags {
                        ids: ids_of(p)?,
                        fav: p["favorite"].as_bool(),
                        hidden: p["hidden"].as_bool(),
                        archived: p["archived"].as_bool(),
                    }])
                    .await?;
                Ok(Value::Null)
            }
            "tags" | "icon" => {
                let (_, drive) = self.drive(p)?;
                let id = str_of(p, "id")?.to_string();
                let op = if cmd == "tags" {
                    Op::Tags {
                        id,
                        tags: serde_json::from_value(p["tags"].clone())?,
                    }
                } else {
                    Op::Icon {
                        id,
                        icon: str_of(p, "icon")?.into(),
                    }
                };
                drive.apply(vec![op]).await?;
                Ok(Value::Null)
            }
            "versions.restore" => {
                let (_, drive) = self.drive(p)?;
                drive
                    .restore_version(str_of(p, "id")?, str_of(p, "blob")?)
                    .await?;
                Ok(Value::Null)
            }
            "activity" => {
                let (_, drive) = self.drive(p)?;
                let state = drive.state.lock().expect("state lock");
                Ok(state
                    .activity
                    .iter()
                    .rev()
                    .take(200)
                    .map(|(at, text)| json!({"at": at, "text": text}))
                    .collect())
            }
            "storage" => {
                let (_, drive) = self.drive(p)?;
                let state = drive.state.lock().expect("state lock");
                let mut by: HashMap<&str, (u64, u64)> = HashMap::new();
                let mut versions = 0;
                for n in state.nodes.values().filter(|n| !n.dir) {
                    let key = if state.in_trash(&n.id) {
                        "trash"
                    } else {
                        category(&n.name)
                    };
                    let slot = by.entry(key).or_default();
                    slot.0 += n.size;
                    slot.1 += 1;
                    versions += n.versions.iter().map(|v| v.size).sum::<u64>();
                }
                let types: Vec<Value> = by
                    .into_iter()
                    .map(|(k, (bytes, count))| json!({"type": k, "bytes": bytes, "count": count}))
                    .collect();
                Ok(json!({"types": types, "versionBytes": versions}))
            }
            "upload" => {
                let (_, drive) = self.drive(p)?;
                let paths: Vec<PathBuf> = serde_json::from_value(p["paths"].clone())?;
                self.enqueue_upload(
                    str_of(p, "account")?,
                    &drive,
                    p["parent"].as_str().unwrap_or(""),
                    &paths,
                    p["conflict"].as_str().unwrap_or("keep_both"),
                    &[],
                )
                .await
            }
            "download" => {
                let (_, drive) = self.drive(p)?;
                let dest = p["dest"]
                    .as_str()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| self.download_dir());
                let count =
                    self.enqueue_download(str_of(p, "account")?, &drive, &ids_of(p)?, &dest)?;
                Ok(json!({"queued": count, "dest": dest}))
            }
            "export" => {
                let (_, drive) = self.drive(p)?;
                let dest = PathBuf::from(str_of(p, "dest")?);
                drive.sync(true).await?;
                let roots: Vec<String> = {
                    let state = drive.state.lock().expect("state lock");
                    state
                        .nodes
                        .values()
                        .filter(|n| n.parent.is_empty() && !n.trashed)
                        .map(|n| n.id.clone())
                        .collect()
                };
                let count = self.enqueue_download(str_of(p, "account")?, &drive, &roots, &dest)?;
                Ok(json!({"queued": count}))
            }
            "queue.list" => Ok(json!({
                "tasks": self.queue.list(p["limit"].as_u64().unwrap_or(500) as usize)?,
                "pending": self.queue.pending()?,
                "held": self.queue.held.load(Ordering::Relaxed),
            })),
            "queue.control" => {
                self.queue.control(str_of(p, "action")?, p["id"].as_i64())?;
                Ok(Value::Null)
            }
            "network" => {
                let online = p["online"].as_bool().unwrap_or(true);
                let blocked = p["metered"].as_bool().unwrap_or(false)
                    && !p["allowMetered"].as_bool().unwrap_or(false);
                self.queue.held.store(!online || blocked, Ordering::Relaxed);
                Ok(Value::Null)
            }
            "open" => {
                let (account, drive) = self.drive(p)?;
                let node = drive.node(str_of(p, "id")?)?;
                let path = self.cached_copy(&account, &drive, &node, "open").await?;
                let mtime = crate::engine::mtime_of(&std::fs::metadata(&path)?);
                account
                    .vault
                    .lock()
                    .expect("vault lock")
                    .opened
                    .insert(path.clone(), (drive.channel, node.id, mtime));
                account.save(&self.key)?;
                Ok(json!({"path": path}))
            }
            "open.check" => {
                // Upload edits made by other apps as new versions.
                let account = self.account(p)?;
                let opened = account.vault.lock().expect("vault lock").opened.clone();
                let mut saved = 0;
                for (path, (channel, id, mtime)) in opened {
                    let Ok(meta) = std::fs::metadata(&path) else {
                        continue;
                    };
                    let changed = crate::engine::mtime_of(&meta);
                    let Ok(drive) = account.open_drive(channel, None) else {
                        continue;
                    };
                    let Ok(node) = drive.node(&id) else { continue };
                    // Wait until the editor has stopped writing.
                    if changed == mtime || now() - changed < 2 {
                        continue;
                    }
                    let mut job = Upload::new(&path, &node.parent, &node.name)?;
                    job.id = id.clone();
                    job.replace = true;
                    let size = job.size;
                    self.queue.add(
                        str_of(p, "account")?,
                        channel,
                        vec![(Job::Upload(job), size)],
                    )?;
                    account
                        .vault
                        .lock()
                        .expect("vault lock")
                        .opened
                        .insert(path, (channel, id, changed));
                    saved += 1;
                }
                account.save(&self.key)?;
                Ok(json!({"saved": saved}))
            }
            "offline.set" => {
                let (account, drive) = self.drive(p)?;
                let ids = ids_of(p)?;
                let on = p["on"].as_bool().unwrap_or(true);
                for id in &ids {
                    let node = drive.node(id)?;
                    if node.dir {
                        return Err(Error::Invalid("Select files to keep offline".into()));
                    }
                    if on {
                        self.cached_copy(&account, &drive, &node, "offline").await?;
                    } else {
                        let _ =
                            std::fs::remove_dir_all(account.dir.join("offline").join(&node.blob));
                    }
                    let mut vault = account.vault.lock().expect("vault lock");
                    let list = vault.offline.entry(drive.channel).or_default();
                    list.retain(|x| x != id);
                    if on {
                        list.push(id.clone());
                    }
                }
                account.save(&self.key)?;
                Ok(Value::Null)
            }
            "preview" => {
                let (account, drive) = self.drive(p)?;
                let node = drive.node(str_of(p, "id")?)?;
                let ext = node
                    .name
                    .rsplit('.')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let offline = account
                    .dir
                    .join("offline")
                    .join(&node.blob)
                    .join(names::sanitize(&node.name));
                let zipped = [
                    "zip", "docx", "xlsx", "pptx", "odt", "ods", "odp", "epub", "jar", "apk",
                ]
                .contains(&ext.as_str());
                if zipped {
                    if node.size > 100 * 1024 * 1024 {
                        return Ok(json!({"type": "unsupported", "reason": "too_large"}));
                    }
                    let path = if offline.exists() {
                        offline
                    } else {
                        self.cached_copy(&account, &drive, &node, "cache").await?
                    };
                    return extract_text(&path, &node.name);
                }
                if ext == "tar" {
                    if node.size > 100 * 1024 * 1024 {
                        return Ok(json!({"type": "unsupported", "reason": "too_large"}));
                    }
                    let path = if offline.exists() {
                        offline
                    } else {
                        self.cached_copy(&account, &drive, &node, "cache").await?
                    };
                    return list_tar_entries(std::fs::File::open(path)?, 2000);
                }
                const TEXT: &[&str] = &[
                    "txt", "md", "json", "csv", "log", "xml", "yaml", "yml", "toml", "ini", "rs",
                    "dart", "js", "ts", "py", "java", "kt", "c", "h", "cpp", "go", "rb", "php",
                    "sh", "html", "css", "svg", "sql",
                ];
                if TEXT.contains(&ext.as_str()) {
                    let mut data = Vec::new();
                    while data.len() < 256 * 1024 {
                        let piece = drive
                            .read_range(&node, data.len() as u64, 256 * 1024 - data.len())
                            .await?;
                        if piece.is_empty() {
                            break;
                        }
                        data.extend(piece);
                    }
                    return Ok(
                        json!({"type": "text", "text": String::from_utf8_lossy(&data), "truncated": node.size > data.len() as u64}),
                    );
                }
                Ok(json!({"type": "url", "url": self.media.url(drive, node)}))
            }
            "cache.clear" => {
                let account = self.account(p)?;
                let _ = std::fs::remove_dir_all(account.dir.join("cache"));
                let active = self.queue.active_upload_paths().unwrap_or_default();
                prune_unused_staging(&account.dir, &active);
                Ok(Value::Null)
            }
            "health" => {
                let (_, drive) = self.drive(p)?;
                Ok(serde_json::to_value(drive.health().await?)?)
            }
            "health.clean" => {
                let (_, drive) = self.drive(p)?;
                Ok(json!({"removed": drive.clean().await?}))
            }
            "share.create" => {
                let (account, drive) = self.drive(p)?;
                let node = drive.node(str_of(p, "id")?)?;
                let server = p["server"].as_str().map(str::to_string).unwrap_or_else(|| {
                    self.settings
                        .lock()
                        .expect("settings lock")
                        .share_server
                        .clone()
                });
                if server.is_empty() {
                    return Err(Error::Invalid(
                        "Set a share server in Settings first".into(),
                    ));
                }
                let link = share::create(
                    &drive,
                    &node,
                    &server,
                    p["ttlHours"].as_u64().unwrap_or(24) as u32,
                )
                .await?;
                account
                    .vault
                    .lock()
                    .expect("vault lock")
                    .shares
                    .push(link.clone());
                account.save(&self.key)?;
                Ok(serde_json::to_value(link)?)
            }
            "share.list" => {
                let account = self.account(p)?;
                let vault = account.vault.lock().expect("vault lock");
                Ok(vault
                    .shares
                    .iter()
                    .filter(|s| s.expires > now())
                    .map(
                        |s| json!({"id": s.id, "name": s.name, "url": s.url, "expires": s.expires}),
                    )
                    .collect())
            }
            "share.revoke" => {
                let account = self.account(p)?;
                let id = str_of(p, "id")?;
                let link = account
                    .vault
                    .lock()
                    .expect("vault lock")
                    .shares
                    .iter()
                    .find(|s| s.id == id)
                    .cloned()
                    .ok_or_else(|| Error::NotFound("link".into()))?;
                share::revoke(&link).await?;
                account
                    .vault
                    .lock()
                    .expect("vault lock")
                    .shares
                    .retain(|s| s.id != id);
                account.save(&self.key)?;
                Ok(Value::Null)
            }
            "backup.add" => {
                let (_, drive) = self.drive(p)?;
                let mut job: Backup = serde_json::from_value({
                    let mut v = p.clone();
                    v["id"] = json!(crypto::random_id());
                    v["parent"] = json!(p["parent"].as_str().unwrap_or(""));
                    v["lastRun"] = json!(0);
                    v
                })?;
                job.channel = drive.channel;
                if !job.path.is_dir() {
                    return Err(Error::Invalid("Choose a folder to back up".into()));
                }
                self.backups.lock().expect("backup lock").push(job.clone());
                self.save_backups()?;
                Ok(json!({"id": job.id}))
            }
            "backup.list" => Ok(serde_json::to_value(
                &*self.backups.lock().expect("backup lock"),
            )?),
            "backup.remove" => {
                let id = str_of(p, "id")?;
                self.backups
                    .lock()
                    .expect("backup lock")
                    .retain(|b| b.id != id);
                self.save_backups()?;
                Ok(Value::Null)
            }
            // Called periodically by the app with the device's conditions, or with `id` to run now.
            "backup.run" => {
                let only = p["id"].as_str();
                let wifi = p["wifi"].as_bool().unwrap_or(true);
                let charging = p["charging"].as_bool().unwrap_or(true);
                let due: Vec<Backup> = self
                    .backups
                    .lock()
                    .expect("backup lock")
                    .iter()
                    .filter(|b| match only {
                        Some(id) => b.id == id,
                        None => {
                            b.every_minutes > 0
                                && now() - b.last_run >= b.every_minutes as i64 * 60
                                && (!b.require_wifi || wifi)
                                && (!b.require_charging || charging)
                        }
                    })
                    .cloned()
                    .collect();
                let mut queued = 0;
                for job in due {
                    let target = json!({"account": job.account, "channel": job.channel});
                    let result = async {
                        // Skip a run while earlier transfers are still going, to avoid duplicates.
                        if self.queue.pending()? > 0 {
                            return Err(Error::Invalid(
                                "Waiting for current transfers to finish".into(),
                            ));
                        }
                        let (_, drive) = self.drive(&target)?;
                        let children: Vec<PathBuf> = std::fs::read_dir(&job.path)?
                            .flatten()
                            .map(|e| e.path())
                            .collect();
                        self.enqueue_upload(
                            &job.account,
                            &drive,
                            &job.parent,
                            &children,
                            "changed",
                            &job.excludes,
                        )
                        .await
                    }
                    .await;
                    let mut list = self.backups.lock().expect("backup lock");
                    if let Some(saved) = list.iter_mut().find(|b| b.id == job.id) {
                        match &result {
                            Ok(v) => {
                                queued += v["queued"].as_u64().unwrap_or(0);
                                saved.last_run = now();
                                saved.last_error.clear();
                            }
                            // Not marking it as run means it is retried on the next tick.
                            Err(e) => saved.last_error = e.to_string(),
                        }
                    }
                }
                self.save_backups()?;
                Ok(json!({"queued": queued}))
            }
            "settings.get" => Ok(serde_json::to_value(
                &*self.settings.lock().expect("settings lock"),
            )?),
            "app.checkUpdate" => {
                let current = p["version"].as_str().unwrap_or("1.0.0");
                let platform = p["platform"].as_str().unwrap_or(std::env::consts::OS);
                let info = crate::update::check_for_update(current, platform).await?;
                Ok(serde_json::to_value(info)?)
            }
            "app.downloadUpdate" => {
                let url = str_of(p, "url")?;
                let asset = str_of(p, "assetName")?;
                let expected = p["sha256"].as_str().filter(|s| !s.is_empty());
                let dest = self.download_dir();
                let (path, sha256, verified) = crate::update::download_update_with_progress(
                    url,
                    asset,
                    expected,
                    &dest,
                    Some(&self.update_progress),
                )
                .await?;
                Ok(json!({
                    "path": path.to_string_lossy(),
                    "sha256": sha256,
                    "verified": verified,
                }))
            }
            "app.updateProgress" => {
                let (active, downloaded, total) = self.update_progress.snapshot();
                Ok(json!({
                    "active": active,
                    "downloaded": downloaded,
                    "total": total,
                }))
            }
            "app.applyUpdate" => {
                let zip = PathBuf::from(str_of(p, "path")?);
                let target_dir = PathBuf::from(str_of(p, "targetDir")?);
                let exe_name = p["exeName"].as_str().unwrap_or("cirro.exe");
                crate::update::spawn_windows_update(&zip, &target_dir, exe_name)?;
                Ok(json!({ "restarting": true }))
            }
            "webdav.start" => {
                let (account, drive) = self.drive(p)?;
                let url = self.webdav.mount(
                    str_of(p, "account")?.to_string(),
                    account.dir.join("staging"),
                    drive,
                );
                Ok(json!({ "url": url, "readOnly": false }))
            }
            "webdav.stop" => {
                let (_, drive) = self.drive(p)?;
                self.webdav.unmount(Some(drive.channel));
                Ok(Value::Null)
            }
            "preview.thumb" => {
                let (account, drive) = self.drive(p)?;
                let node = drive.node(str_of(p, "id")?)?;
                if node.dir
                    || !crate::thumbs::is_image_name(&node.name)
                    || node.size > crate::thumbs::THUMB_MAX_SOURCE_BYTES
                {
                    return Ok(json!({ "mime": Value::Null }));
                }
                let cache_dir = account.dir.join("cache");
                let key = drive.master_key();
                let jpeg = if let Some(cached) =
                    crate::thumbs::load_thumbnail(&cache_dir, &node.blob, key)
                {
                    cached
                } else {
                    let bytes = drive.read_range(&node, 0, node.size as usize).await?;
                    let thumb = crate::thumbs::generate_thumbnail(&bytes)?;
                    let _ = crate::thumbs::save_thumbnail(&cache_dir, &node.blob, key, &thumb);
                    thumb
                };
                use base64::{Engine, engine::general_purpose::STANDARD as B64};
                Ok(json!({ "mime": "image/jpeg", "data": B64.encode(jpeg) }))
            }
            "settings.set" => {
                {
                    let mut settings = self.settings.lock().expect("settings lock");
                    let mut merged = serde_json::to_value(&*settings)?;
                    if let (Some(into), Some(from)) =
                        (merged.as_object_mut(), p["settings"].as_object())
                    {
                        into.extend(from.clone());
                    }
                    *settings = serde_json::from_value(merged)?;
                    write_atomic(
                        &self.root.join("settings.json"),
                        &serde_json::to_vec(&*settings)?,
                    )?;
                }
                self.apply_settings();
                Ok(Value::Null)
            }
            _ => Err(Error::Invalid(format!("unknown command {cmd}"))),
        }
    }

    /// Run a command and wrap the outcome as `{ok}` or `{error}`.
    pub async fn dispatch(self: &Arc<Self>, request: &str) -> Value {
        let result = match serde_json::from_str::<Value>(request) {
            Ok(v) => self.call(&v).await,
            Err(e) => Err(e.into()),
        };
        envelope(result)
    }
}

pub fn envelope(result: Result<Value>) -> Value {
    match result {
        Ok(v) => json!({"ok": v}),
        Err(e) => {
            let retry = if let Error::Flood(s) = e {
                Some(s)
            } else {
                None
            };
            json!({"error": {"code": e.code(), "message": e.to_string(), "retryAfter": retry}})
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_tar_header(name: &str, size: u64, typeflag: u8) -> [u8; 512] {
        let mut h = [0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        let sz = format!("{size:011o}\0");
        h[124..136].copy_from_slice(sz.as_bytes());
        h[156] = typeflag;
        h
    }

    #[test]
    fn lists_tar_entries_without_extracting() {
        let mut archive = Vec::new();
        archive.extend_from_slice(&make_tar_header("docs/", 0, b'5'));
        archive.extend_from_slice(&make_tar_header("docs/hello.txt", 5, b'0'));
        let mut data = [0u8; 512];
        data[..5].copy_from_slice(b"hello");
        archive.extend_from_slice(&data);
        archive.extend_from_slice(&[0u8; 1024]); // EOF blocks

        let result = list_tar_entries(std::io::Cursor::new(archive), 100).unwrap();
        assert_eq!(result["type"], "archive");
        let entries = result["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["name"], "docs/");
        assert_eq!(entries[0]["dir"], true);
        assert_eq!(entries[1]["name"], "docs/hello.txt");
        assert_eq!(entries[1]["size"], 5);
        assert_eq!(entries[1]["dir"], false);
    }

    #[test]
    fn prune_unused_staging_keeps_active_and_removes_stale() {
        let root = std::env::temp_dir().join(format!("cirro-prune-{}", crypto::random_id()));
        let active_dir = root.join("staging").join("active");
        let stale_dir = root.join("staging").join("stale");
        std::fs::create_dir_all(&active_dir).unwrap();
        std::fs::create_dir_all(&stale_dir).unwrap();
        let active_file = active_dir.join("file.bin");
        std::fs::write(&active_file, b"keep").unwrap();
        std::fs::write(stale_dir.join("old.bin"), b"drop").unwrap();

        prune_unused_staging(&root, std::slice::from_ref(&active_file));
        assert!(active_file.exists());
        assert!(!stale_dir.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn sha256_file_hex_matches_known_digest() {
        let path = std::env::temp_dir().join(format!("cirro-sha-{}", crypto::random_id()));
        std::fs::write(&path, b"hello").unwrap();
        let digest = sha256_file_hex(&path).unwrap();
        assert_eq!(
            digest,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        let _ = std::fs::remove_file(&path);
    }
}
