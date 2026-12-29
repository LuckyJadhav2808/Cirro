//! Persistent transfer queue: survives restarts, waits out floods and outages.
use crate::engine::{Drive, Limiter, Upload, now};
use crate::{Error, Result, crypto};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Job {
    Upload(Upload),
    Download {
        node: String,
        name: String,
        dest: PathBuf,
    },
}

impl Job {
    pub fn name(&self) -> &str {
        match self {
            Job::Upload(u) => &u.name,
            Job::Download { name, .. } => name,
        }
    }
}

#[derive(Serialize)]
pub struct TaskView {
    pub id: i64,
    pub account: String,
    pub channel: i64,
    pub kind: &'static str,
    pub name: String,
    pub state: String,
    pub total: u64,
    pub done: u64,
    /// Bytes per second.
    pub speed: u64,
    pub eta: Option<u64>,
    pub error: Option<String>,
}

/// Returns the open drive, or `None` while it is locked or signed out.
pub type Lookup = Arc<dyn Fn(&str, i64) -> Option<Arc<Drive>> + Send + Sync>;

struct Running {
    handle: tokio::task::AbortHandle,
    progress: Arc<AtomicU64>,
    sample: (Instant, u64),
    speed: f64,
}

pub struct Queue {
    db: Mutex<Connection>,
    /// Job details hold file names and paths, so they are sealed at rest.
    key: [u8; 32],
    running: Mutex<HashMap<i64, Running>>,
    lookup: Lookup,
    pub up: Arc<Limiter>,
    pub down: Arc<Limiter>,
    pub concurrency: AtomicU32,
    /// Set while offline or on a disallowed metered network.
    pub held: AtomicBool,
}

impl Queue {
    pub fn open(path: &Path, key: [u8; 32], lookup: Lookup) -> Result<Arc<Self>> {
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(10))?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS task(id INTEGER PRIMARY KEY AUTOINCREMENT, account TEXT,
               channel INTEGER, job BLOB, state TEXT, total INTEGER, done INTEGER DEFAULT 0,
               error TEXT, attempts INTEGER DEFAULT 0, not_before INTEGER DEFAULT 0);
             CREATE INDEX IF NOT EXISTS task_state ON task(state, not_before);
             UPDATE task SET state='queued' WHERE state='running';",
        )?;
        Ok(Arc::new(Self {
            db: Mutex::new(db),
            key,
            running: Default::default(),
            lookup,
            up: Default::default(),
            down: Default::default(),
            concurrency: AtomicU32::new(3),
            held: AtomicBool::new(false),
        }))
    }

    fn seal(&self, job: &Job) -> Result<Vec<u8>> {
        Ok(crypto::seal(
            &self.key,
            b"stowage/job",
            &serde_json::to_vec(job)?,
        ))
    }

    fn unseal(&self, blob: &[u8]) -> Result<Job> {
        Ok(serde_json::from_slice(&crypto::open(
            &self.key,
            b"stowage/job",
            blob,
        )?)?)
    }

    pub fn add(&self, account: &str, channel: i64, jobs: Vec<(Job, u64)>) -> Result<()> {
        let mut db = self.db.lock().expect("db lock");
        let tx = db.transaction()?;
        for (job, total) in jobs {
            tx.execute(
                "INSERT INTO task(account, channel, job, state, total) VALUES (?1,?2,?3,'queued',?4)",
                params![account, channel, self.seal(&job)?, total as i64],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    fn exec(&self, sql: &str, p: impl rusqlite::Params) -> Result<usize> {
        Ok(self.db.lock().expect("db lock").execute(sql, p)?)
    }

    fn stop(&self, id: Option<i64>) {
        let mut running = self.running.lock().expect("running lock");
        let ids: Vec<i64> = running
            .keys()
            .copied()
            .filter(|k| id.is_none_or(|i| i == *k))
            .collect();
        for id in ids {
            if let Some(r) = running.remove(&id) {
                r.handle.abort();
                let done = r.progress.load(Ordering::Relaxed) as i64;
                let _ = self.exec("UPDATE task SET done=?2 WHERE id=?1", params![id, done]);
            }
        }
    }

    /// Stop the running transfers of a drive that is being locked. Transfers the
    /// user paused stay paused.
    pub fn suspend_drive(&self, account: &str, channel: i64) -> Result<()> {
        let ids: Vec<i64> = {
            let db = self.db.lock().expect("db lock");
            let mut stmt = db.prepare(
                "SELECT id FROM task WHERE account=?1 AND channel=?2 AND state='running'",
            )?;
            let rows = stmt.query_map(params![account, channel], |r| r.get(0))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        for id in ids {
            self.stop(Some(id));
            self.exec("UPDATE task SET state='locked' WHERE id=?1", [id])?;
        }
        Ok(())
    }

    /// `action`: pause, resume, cancel, retry or clear. `None` applies to all.
    pub fn control(&self, action: &str, id: Option<i64>) -> Result<()> {
        let filter = "(?1 IS NULL OR id=?1)";
        match action {
            "pause" => {
                self.stop(id);
                self.exec(&format!("UPDATE task SET state='paused' WHERE state IN ('queued','running','waiting','locked') AND {filter}"), [id])?;
            }
            "resume" | "retry" => {
                self.exec(&format!("UPDATE task SET state='queued', attempts=0, not_before=0, error=NULL WHERE state IN ('paused','failed','waiting') AND {filter}"), [id])?;
            }
            "cancel" => {
                self.stop(id);
                self.cleanup_partials(id)?;
                self.exec(
                    &format!("DELETE FROM task WHERE state!='done' AND {filter}"),
                    [id],
                )?;
            }
            "clear" => {
                self.exec(
                    &format!("DELETE FROM task WHERE state='done' AND {filter}"),
                    [id],
                )?;
            }
            _ => return Err(Error::Invalid("unknown queue action".into())),
        }
        Ok(())
    }

    /// Remove the temporary files of cancelled downloads.
    fn cleanup_partials(&self, id: Option<i64>) -> Result<()> {
        let db = self.db.lock().expect("db lock");
        let mut stmt =
            db.prepare("SELECT job FROM task WHERE state!='done' AND (?1 IS NULL OR id=?1)")?;
        let blobs = stmt.query_map([id], |r| r.get::<_, Vec<u8>>(0))?;
        for blob in blobs {
            if let Ok(Job::Download { dest, .. }) = self.unseal(&blob?) {
                let (Some(dir), Some(name)) = (dest.parent(), dest.file_name()) else {
                    continue;
                };
                let prefix = format!("{}.", name.to_string_lossy());
                for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                    let n = e.file_name().to_string_lossy().into_owned();
                    if n.starts_with(&prefix) && n.ends_with(".stwpart") {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
        }
        Ok(())
    }

    pub fn forget_account(&self, account: &str) -> Result<()> {
        let ids: Vec<i64> = {
            let db = self.db.lock().expect("db lock");
            let mut stmt = db.prepare("SELECT id FROM task WHERE account=?1")?;
            let rows = stmt.query_map([account], |r| r.get(0))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        for id in ids {
            self.stop(Some(id));
        }
        self.exec("DELETE FROM task WHERE account=?1", [account])?;
        Ok(())
    }

    /// Unfinished uploads and downloads that have not failed.
    pub fn pending(&self) -> Result<usize> {
        let db = self.db.lock().expect("db lock");
        let n: i64 = db.query_row(
            "SELECT COUNT(*) FROM task WHERE state IN ('queued','running','waiting')",
            [],
            |r| r.get(0),
        )?;
        Ok(n as usize)
    }

    /// Source paths of uploads that have not completed or failed yet.
    pub fn active_upload_paths(&self) -> Result<Vec<PathBuf>> {
        let db = self.db.lock().expect("db lock");
        let mut stmt = db.prepare(
            "SELECT job FROM task WHERE state IN ('queued','running','waiting','paused','locked')",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            if let Ok(Job::Upload(u)) = self.unseal(&r.get::<_, Vec<u8>>(0)?) {
                out.push(u.path);
            }
        }
        Ok(out)
    }

    pub fn list(&self, limit: usize) -> Result<Vec<TaskView>> {
        let mut running = self.running.lock().expect("running lock");
        let db = self.db.lock().expect("db lock");
        let mut stmt = db.prepare(
            "SELECT id,account,channel,job,state,total,done,error FROM task
             ORDER BY CASE state WHEN 'running' THEN 0 WHEN 'done' THEN 2 ELSE 1 END, id LIMIT ?1",
        )?;
        let mut rows = stmt.query([limit as i64])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let Ok(job) = self.unseal(&r.get::<_, Vec<u8>>(3)?) else {
                continue;
            };
            let total = r.get::<_, i64>(5)? as u64;
            let mut done = r.get::<_, i64>(6)? as u64;
            let (mut speed, mut eta) = (0, None);
            if let Some(run) = running.get_mut(&id) {
                done = run.progress.load(Ordering::Relaxed);
                let elapsed = run.sample.0.elapsed().as_secs_f64();
                if elapsed >= 0.5 {
                    let current = done.saturating_sub(run.sample.1) as f64 / elapsed;
                    run.speed = if run.speed == 0.0 {
                        current
                    } else {
                        0.7 * run.speed + 0.3 * current
                    };
                    run.sample = (Instant::now(), done);
                }
                speed = run.speed as u64;
                eta = (speed > 0).then(|| total.saturating_sub(done) / speed);
            }
            out.push(TaskView {
                id,
                account: r.get(1)?,
                channel: r.get(2)?,
                kind: if matches!(job, Job::Upload(_)) {
                    "upload"
                } else {
                    "download"
                },
                name: job.name().to_string(),
                state: r.get(4)?,
                total,
                done: done.min(total),
                speed,
                eta,
                error: r.get(7)?,
            });
        }
        Ok(out)
    }

    /// Start as many ready tasks as the concurrency limit allows.
    pub fn tick(self: &Arc<Self>) -> Result<()> {
        if self.held.load(Ordering::Relaxed) {
            self.stop(None);
            self.exec("UPDATE task SET state='queued' WHERE state='running'", [])?;
            return Ok(());
        }
        loop {
            let active = self.running.lock().expect("running lock").len();
            if active >= self.concurrency.load(Ordering::Relaxed) as usize {
                return Ok(());
            }
            let next = self
                .db
                .lock()
                .expect("db lock")
                .query_row(
                    "SELECT id,account,channel,job,attempts FROM task
                     WHERE state IN ('queued','waiting','locked') AND not_before<=?1
                     ORDER BY not_before, id LIMIT 1",
                    [now()],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, Vec<u8>>(3)?,
                            r.get::<_, u32>(4)?,
                        ))
                    },
                )
                .optional()?;
            let Some((id, account, channel, blob, attempts)) = next else {
                return Ok(());
            };
            let Some(drive) = (self.lookup)(&account, channel) else {
                // Look again shortly; the drive may get unlocked.
                self.exec(
                    "UPDATE task SET state='locked', not_before=?2 WHERE id=?1",
                    params![id, now() + 2],
                )?;
                continue;
            };
            let job = match self.unseal(&blob) {
                Ok(j) => j,
                Err(e) => {
                    self.exec(
                        "UPDATE task SET state='failed', error=?2 WHERE id=?1",
                        params![id, e.to_string()],
                    )?;
                    continue;
                }
            };
            self.exec(
                "UPDATE task SET state='running', error=NULL WHERE id=?1",
                [id],
            )?;
            let progress = Arc::new(AtomicU64::new(0));
            let mut running = self.running.lock().expect("running lock");
            let queue = self.clone();
            let counter = progress.clone();
            let task = tokio::spawn(async move {
                let result = queue.run(id, &drive, job, &counter).await;
                queue.finish(id, attempts, counter.load(Ordering::Relaxed), result);
            });
            running.insert(
                id,
                Running {
                    handle: task.abort_handle(),
                    progress,
                    sample: (Instant::now(), 0),
                    speed: 0.0,
                },
            );
        }
    }

    async fn run(&self, id: i64, drive: &Drive, job: Job, progress: &Arc<AtomicU64>) -> Result<()> {
        match job {
            Job::Upload(mut up) => {
                drive
                    .upload(&mut up, &self.up, progress, |state| {
                        let done = (state.done_parts as u64 * drive.part_size).min(state.size);
                        self.exec(
                            "UPDATE task SET job=?2, done=?3, total=?4, attempts=0 WHERE id=?1",
                            params![
                                id,
                                self.seal(&Job::Upload(state.clone()))?,
                                done as i64,
                                state.size as i64
                            ],
                        )
                        .map(drop)
                    })
                    .await
            }
            Job::Download { node, dest, .. } => {
                let node = match drive.node(&node) {
                    Ok(n) => n,
                    // Possibly added by another device since we last looked.
                    Err(_) => {
                        drive.sync(false).await?;
                        drive.node(&node)?
                    }
                };
                drive.download(&node, &dest, &self.down, progress).await
            }
        }
    }

    fn finish(&self, id: i64, attempts: u32, done: u64, result: Result<()>) {
        self.running.lock().expect("running lock").remove(&id);
        let (state, error, wait) = match &result {
            Ok(()) => ("done", None, 0),
            Err(Error::Flood(secs)) => ("waiting", Some(result_text(&result)), *secs as i64 + 1),
            Err(Error::Network(_)) => ("waiting", Some(result_text(&result)), 1 << attempts.min(6)),
            Err(Error::Locked) => ("locked", None, 2),
            Err(Error::DiskFull) => ("paused", Some(result_text(&result)), 0),
            Err(_) => ("failed", Some(result_text(&result)), 0),
        };
        // Flood waits are expected behaviour and do not lengthen the backoff.
        let attempts = match &result {
            Err(Error::Network(_)) => attempts + 1,
            _ => attempts,
        };
        let _ = self.exec(
            "UPDATE task SET state=?2, error=?3, not_before=?4, done=?5, attempts=?6 WHERE id=?1 AND state='running'",
            params![id, state, error, if wait > 0 { now() + wait } else { 0 }, done as i64, attempts],
        );
    }
}

fn result_text(r: &Result<()>) -> String {
    r.as_ref()
        .err()
        .map(ToString::to_string)
        .unwrap_or_default()
}
