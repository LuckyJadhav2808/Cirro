//! End-to-end behaviour against the folder backend with injected faults.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use stowage_core::crypto::SEG_PLAIN;
use stowage_core::engine::{Drive, Limiter, Upload, new_descriptor, unlock};
use stowage_core::format::{Descriptor, Op, Record};
use stowage_core::index::State;
use stowage_core::media::MediaServer;
use stowage_core::remote::{Msg, Remote, local::LocalRemote};
use stowage_core::transfer::{Job, Queue};
use stowage_core::{Error, crypto};

const PART: u64 = 16 * SEG_PLAIN as u64; // ~1 MiB parts keep tests quick

struct Env {
    dir: PathBuf,
}

impl Env {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("stowage-{name}-{}", crypto::random_id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    fn file(&self, name: &str, len: usize) -> PathBuf {
        let path = self.dir.join(name);
        let data: Vec<u8> = (0..len).map(|i| (i * 31 + i / 977) as u8).collect();
        std::fs::write(&path, data).unwrap();
        path
    }

    fn cloud(&self) -> Arc<LocalRemote> {
        Arc::new(LocalRemote::new(self.dir.join("cloud")).unwrap())
    }

    /// One "device": its own cache, sharing the cloud.
    fn device(
        &self,
        remote: Arc<LocalRemote>,
        channel: i64,
        d: &Descriptor,
        key: Option<[u8; 32]>,
        name: &str,
    ) -> Arc<Drive> {
        let mut drive = Drive::open(
            remote,
            channel,
            d.clone(),
            key,
            self.dir.join(format!("{name}.db")),
        )
        .unwrap();
        drive.part_size = PART;
        Arc::new(drive)
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn drive_with(
    env: &Env,
    password: Option<&str>,
) -> (Arc<LocalRemote>, Arc<Drive>, Option<String>) {
    let remote = env.cloud();
    let (d, key, recovery) = new_descriptor("Test", password).unwrap();
    let channel = remote.create_drive("t", &d.encode()).await.unwrap();
    let drive = env.device(remote.clone(), channel, &d, key, "a");
    (remote, drive, recovery)
}

async fn put(drive: &Drive, path: &Path) -> Result<Upload, Error> {
    let name = path.file_name().unwrap().to_string_lossy();
    let mut job = Upload::new(path, "", &name)?;
    drive
        .upload(&mut job, &Default::default(), &Default::default(), |_| {
            Ok(())
        })
        .await?;
    Ok(job)
}

async fn fetch(env: &Env, drive: &Drive, id: &str, to: &str) -> Vec<u8> {
    let dest = env.dir.join(to);
    let node = drive.node(id).unwrap();
    drive
        .download(&node, &dest, &Default::default(), &Default::default())
        .await
        .unwrap();
    std::fs::read(dest).unwrap()
}

async fn batch_roundtrip(password: Option<&str>) {
    let env = Env::new("batch");
    let (remote, drive, _) = drive_with(&env, password).await;
    let part = PART as usize;
    let sizes = [
        ("empty.txt", 0),
        ("small.bin", 10),
        ("exact part.bin", part),
        ("part plus one.bin", part + 1),
        ("très grand 文件.bin", part * 7 + 12345),
    ];
    let mut ids = Vec::new();
    for (name, len) in sizes {
        let path = env.file(name, len);
        ids.push((put(&drive, &path).await.unwrap().id, path));
    }
    // A second device finds the drive, unlocks it and reads everything.
    let found = remote.list_drives().await.unwrap();
    let d = Descriptor::decode(&found[0].descriptor).unwrap();
    let key = password.map(|p| unlock(&d, p).unwrap());
    let second = env.device(env.cloud(), found[0].id, &d, key, "b");
    second.sync(true).await.unwrap();
    for (id, source) in &ids {
        assert_eq!(
            fetch(&env, &second, id, &format!("out-{id}")).await,
            std::fs::read(source).unwrap()
        );
    }
    // Offline browsing: a fresh object with only the local cache.
    let offline = env.device(env.cloud(), found[0].id, &d, key, "b");
    assert_eq!(offline.state.lock().unwrap().nodes.len(), sizes.len());
}

#[tokio::test]
async fn mixed_batch_reaches_a_second_device() {
    batch_roundtrip(None).await;
}

#[tokio::test]
async fn encrypted_batch_reaches_a_second_device() {
    batch_roundtrip(Some("correct horse")).await;
}

#[tokio::test]
async fn encryption_leaks_nothing_and_recovery_key_works() {
    let env = Env::new("enc");
    let (remote, drive, recovery) = drive_with(&env, Some("correct horse")).await;
    let secret = b"TOP-SECRET-CONTENT".repeat(100);
    let path = env.dir.join("salary-secret.txt");
    std::fs::write(&path, &secret).unwrap();
    put(&drive, &path).await.unwrap();
    drive.mkdir("", "secret-folder").await.unwrap();
    for entry in std::fs::read_dir(env.dir.join("cloud").join(drive.channel.to_string())).unwrap() {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains("salary")
                && !text.contains("secret-folder")
                && !text.contains("TOP-SECRET")
        );
    }
    let d = Descriptor::decode(&remote.list_drives().await.unwrap()[0].descriptor).unwrap();
    assert!(unlock(&d, "wrong password").is_err());
    assert!(unlock(&d, &recovery.unwrap().to_lowercase()).is_ok());
    let cache = std::fs::read(env.dir.join("a.db")).unwrap();
    assert!(!String::from_utf8_lossy(&cache).contains("salary"));
}

#[tokio::test]
async fn upload_resumes_after_disconnect_without_resending_parts() {
    let env = Env::new("resume");
    let (remote, drive, _) = drive_with(&env, Some("correct horse")).await;
    let path = env.file("big.bin", PART as usize * 5);
    let mut job = Upload::new(&path, "", "big.bin").unwrap();
    remote.faults.lock().unwrap().drop_after_chunks = Some(7);
    let err = drive
        .upload(&mut job, &Default::default(), &Default::default(), |_| {
            Ok(())
        })
        .await
        .unwrap_err();
    assert!(err.is_transient(), "{err}");
    let done = job.done_parts;
    assert!((2..5).contains(&done));
    let before = remote.uploads.load(Ordering::Relaxed);
    drive
        .upload(&mut job, &Default::default(), &Default::default(), |_| {
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(remote.uploads.load(Ordering::Relaxed) - before, 5 - done);
    assert_eq!(
        fetch(&env, &drive, &job.id, "out").await,
        std::fs::read(path).unwrap()
    );
}

#[tokio::test]
async fn download_resumes_and_detects_corruption() {
    let env = Env::new("dl");
    for password in [None, Some("correct horse")] {
        let (remote, drive, _) = drive_with(&env, password).await;
        let path = env.file("data.bin", PART as usize * 3 + 99);
        let job = put(&drive, &path).await.unwrap();
        let node = drive.node(&job.id).unwrap();
        let dest = env.dir.join(format!("out-{}", job.id));
        remote.faults.lock().unwrap().drop_after_chunks = Some(3);
        let p = Arc::new(AtomicU64::new(0));
        assert!(
            drive
                .download(&node, &dest, &Default::default(), &p)
                .await
                .is_err()
        );
        assert!(!dest.exists(), "no half-written file may appear");
        drive
            .download(&node, &dest, &Default::default(), &p)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), std::fs::read(&path).unwrap());
        assert_eq!(p.load(Ordering::Relaxed), node.size);

        // Flip one stored byte: the download must fail, not deliver bad data.
        let msg = drive
            .state
            .lock()
            .unwrap()
            .parts(&node.blob, node.parts)
            .unwrap()[1]
            .msg;
        let stored = env
            .dir
            .join("cloud")
            .join(drive.channel.to_string())
            .join(format!("{msg}.bin"));
        let mut bytes = std::fs::read(&stored).unwrap();
        bytes[100] ^= 1;
        std::fs::write(&stored, bytes).unwrap();
        let bad = env.dir.join("bad");
        let err = drive
            .download(&node, &bad, &Default::default(), &p)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Corrupt(_)), "{err}");
        assert!(!bad.exists());
    }
}

fn queue(env: &Env, drive: Arc<Drive>, key: [u8; 32]) -> Arc<Queue> {
    Queue::open(
        &env.dir.join("queue.db"),
        key,
        Arc::new(move |_, _| Some(drive.clone())),
    )
    .unwrap()
}

async fn settle(q: &Arc<Queue>, seconds: u64) {
    let end = std::time::Instant::now() + Duration::from_secs(seconds);
    loop {
        q.tick().unwrap();
        if q.pending().unwrap() == 0 {
            return;
        }
        assert!(std::time::Instant::now() < end, "queue did not settle");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn queue_survives_flood_outage_and_crash() {
    let env = Env::new("queue");
    let (remote, drive, _) = drive_with(&env, None).await;
    let key = crypto::random::<32>();
    let paths: Vec<PathBuf> = (0..12)
        .map(|i| {
            env.file(
                &format!("f{i}.bin"),
                if i == 0 { PART as usize * 4 } else { 1000 + i },
            )
        })
        .collect();
    let jobs = paths
        .iter()
        .map(|p| {
            let u = Upload::new(p, "", &p.file_name().unwrap().to_string_lossy()).unwrap();
            let size = u.size;
            (Job::Upload(u), size)
        })
        .collect();
    let q = queue(&env, drive.clone(), key);
    q.add("acc", drive.channel, jobs).unwrap();
    {
        let mut f = remote.faults.lock().unwrap();
        f.floods = 2;
        f.delay_ms = 15;
    }
    // Run briefly, then "crash": stop everything without any orderly shutdown.
    for _ in 0..6 {
        q.tick().unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(q.pending().unwrap() > 0);
    q.control("pause", None).unwrap();
    q.control("resume", None).unwrap();
    q.held.store(true, Ordering::Relaxed);
    q.tick().unwrap();
    drop(q);
    remote.faults.lock().unwrap().offline = true;
    let q = queue(&env, drive.clone(), key);
    for _ in 0..10 {
        q.tick().unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        q.pending().unwrap() > 0,
        "waits during the outage instead of failing"
    );
    assert!(q.list(100).unwrap().iter().all(|t| t.state != "failed"));
    remote.faults.lock().unwrap().offline = false;
    settle(&q, 40).await;
    drive.sync(true).await.unwrap();
    let files: Vec<_> = drive
        .state
        .lock()
        .unwrap()
        .nodes
        .values()
        .cloned()
        .collect();
    assert_eq!(files.len(), 12, "every file exactly once");
    for n in files {
        let source = paths.iter().find(|p| p.ends_with(&n.name)).unwrap();
        assert_eq!(
            fetch(&env, &drive, &n.id, &format!("out-{}", n.id)).await,
            std::fs::read(source).unwrap()
        );
    }
}

#[tokio::test]
async fn health_copy_delete_and_leftovers() {
    let env = Env::new("health");
    let (remote, drive, _) = drive_with(&env, None).await;
    let job = put(&drive, &env.file("a.bin", PART as usize * 2 + 1))
        .await
        .unwrap();
    let folder = drive.mkdir("", "backup").await.unwrap();
    drive
        .copy(std::slice::from_ref(&job.id), &folder)
        .await
        .unwrap();
    let messages = || {
        std::fs::read_dir(env.dir.join("cloud").join(drive.channel.to_string()))
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|x| x == "bin")
            })
            .count()
    };
    assert_eq!(messages(), 3, "copy shares data");
    drive.delete_forever(vec![job.id.clone()]).await.unwrap();
    assert_eq!(messages(), 3, "data still used by the copy");
    let copy = drive
        .state
        .lock()
        .unwrap()
        .nodes
        .values()
        .find(|n| !n.dir)
        .unwrap()
        .clone();
    let msg = drive
        .state
        .lock()
        .unwrap()
        .parts(&copy.blob, copy.parts)
        .unwrap()[0]
        .msg;
    remote.delete(drive.channel, &[msg]).await.unwrap();
    let report = drive.health().await.unwrap();
    assert_eq!(report.damaged.len(), 1);
    assert!(
        report.leftover_messages.is_empty(),
        "recent parts are never removed"
    );
    drive.delete_forever(vec![folder]).await.unwrap();
    assert_eq!(messages(), 0);
}

#[tokio::test]
async fn two_devices_converge_and_forwarded_files_import() {
    let env = Env::new("multi");
    let (remote, a, _) = drive_with(&env, None).await;
    let b = env.device(env.cloud(), a.channel, &a.descriptor, None, "b");
    a.mkdir("", "Photos").await.unwrap();
    b.mkdir("", "photos").await.unwrap();
    let x = a.mkdir("", "x").await.unwrap();
    a.sync(false).await.unwrap();
    b.sync(false).await.unwrap();
    let y = b.mkdir("", "y").await.unwrap();
    a.sync(false).await.unwrap();
    // Concurrent moves that would form a cycle: the later one is ignored.
    a.apply(vec![Op::Move {
        id: x.clone(),
        par: y.clone(),
    }])
    .await
    .unwrap();
    b.apply(vec![Op::Move {
        id: y.clone(),
        par: x.clone(),
    }])
    .await
    .unwrap();
    // A file forwarded in by the official app has no caption of ours.
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    let (ctx, crx) = tokio::sync::oneshot::channel();
    tx.send(vec![7u8; 100]).await.unwrap();
    drop(tx);
    ctx.send("holiday".to_string()).unwrap();
    remote
        .upload(a.channel, crx, "../../evil\u{202E}.txt", 100, rx)
        .await
        .unwrap();
    a.sync(true).await.unwrap();
    b.sync(true).await.unwrap();
    let snapshot = |d: &Drive| {
        let s = d.state.lock().unwrap();
        let mut v: Vec<_> = s
            .nodes
            .values()
            .map(|n| (n.id.clone(), n.name.clone(), n.parent.clone()))
            .collect();
        v.sort();
        v
    };
    assert_eq!(snapshot(&a), snapshot(&b));
    let names: Vec<String> = snapshot(&a).into_iter().map(|n| n.1).collect();
    assert!(
        names.contains(&"Photos".to_string()) && names.contains(&"photos (2)".to_string()),
        "{names:?}"
    );
    let imported = a
        .state
        .lock()
        .unwrap()
        .nodes
        .values()
        .find(|n| n.id.starts_with('x') && !n.dir)
        .cloned()
        .unwrap();
    assert_eq!(imported.name, ".._.._evil.txt");
    assert_eq!(fetch(&env, &a, &imported.id, "imp").await, vec![7u8; 100]);
}

#[tokio::test]
async fn streaming_serves_ranges_of_encrypted_files() {
    let env = Env::new("media");
    let (_, drive, _) = drive_with(&env, Some("correct horse")).await;
    let path = env.file("clip.mp4", PART as usize * 2 + 500);
    let job = put(&drive, &path).await.unwrap();
    let server = MediaServer::start().await.unwrap();
    let url = server.url(drive.clone(), drive.node(&job.id).unwrap());
    let data = std::fs::read(path).unwrap();
    let http = reqwest::Client::new();
    let (a, b) = (PART as usize - 70_000, PART as usize + 70_000);
    let res = http
        .get(&url)
        .header("Range", format!("bytes={a}-{b}"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 206);
    assert_eq!(res.bytes().await.unwrap(), &data[a..=b]);
    assert_eq!(
        http.get(&url).send().await.unwrap().bytes().await.unwrap(),
        data
    );
    server.revoke(Some(drive.channel));
    assert_eq!(http.get(&url).send().await.unwrap().status(), 404);
}

#[tokio::test]
async fn bandwidth_limit_is_applied() {
    let limiter = Arc::new(Limiter::default());
    limiter.bytes_per_sec.store(1_000_000, Ordering::Relaxed);
    let start = std::time::Instant::now();
    for _ in 0..4 {
        limiter.take(100_000).await;
    }
    assert!(start.elapsed() >= Duration::from_millis(290));
}

#[test]
fn large_library_folds_and_searches() {
    let mut state = State::default();
    let n = 100_000;
    let start = std::time::Instant::now();
    for i in 0..n {
        let record = Record::Ops {
            at: 1,
            ops: vec![Op::Mkdir {
                id: format!("d{i}"),
                par: if i < 100 {
                    String::new()
                } else {
                    format!("d{}", i % 100)
                },
                n: format!("holiday folder {i}"),
            }],
        };
        state.apply(
            &Msg {
                id: i + 1,
                date: 1,
                text: record.encode(None).unwrap(),
                doc: None,
            },
            None,
        );
        if i == 20_000 {
            println!("first 20k folded in {:?}", start.elapsed());
        }
    }
    println!("folded {n} records in {:?}", start.elapsed());
    let start = std::time::Instant::now();
    assert_eq!(state.search("holiday 99999").unwrap().len(), 1);
    println!("index build + search: {:?}", start.elapsed());
    let start = std::time::Instant::now();
    state.search("fold").unwrap();
    println!("warm search: {:?}", start.elapsed());
}

#[tokio::test]
async fn small_files_need_no_history_requests_and_nothing_is_skipped() {
    let env = Env::new("calls");
    let (remote, a, _) = drive_with(&env, None).await;
    let other = env.device(env.cloud(), a.channel, &a.descriptor, None, "b");
    // The other device writes more than the sync overlap before we upload.
    for i in 0..30 {
        other.mkdir("", &format!("theirs {i}")).await.unwrap();
    }
    for i in 0..10 {
        put(&a, &env.file(&format!("mine{i}"), 50)).await.unwrap();
    }
    a.mkdir("", "after").await.unwrap();
    assert_eq!(remote.history_calls.load(Ordering::Relaxed), 0);
    a.sync(false).await.unwrap();
    assert_eq!(a.state.lock().unwrap().nodes.len(), 41);
}

#[tokio::test]
async fn resume_reuploads_parts_removed_while_paused() {
    let env = Env::new("gone");
    let (remote, drive, _) = drive_with(&env, None).await;
    let path = env.file("big.bin", PART as usize * 4);
    let mut job = Upload::new(&path, "", "big.bin").unwrap();
    remote.faults.lock().unwrap().drop_after_chunks = Some(5);
    assert!(
        drive
            .upload(&mut job, &Default::default(), &Default::default(), |_| Ok(
                ()
            ))
            .await
            .is_err()
    );
    assert!(job.done_parts > 0);
    drive.sync(true).await.unwrap();
    let first = drive.state.lock().unwrap().blobs[&job.blob][&0].msg;
    remote.delete(drive.channel, &[first]).await.unwrap();
    drive
        .upload(&mut job, &Default::default(), &Default::default(), |_| {
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        fetch(&env, &drive, &job.id, "out").await,
        std::fs::read(path).unwrap()
    );
}

#[tokio::test]
async fn longest_names_fit_the_free_account_caption_limit() {
    let env = Env::new("caption");
    let (_, drive, _) = drive_with(&env, Some("correct horse")).await;
    let source = env.file("s", 10);
    let parent = drive.mkdir("", "p").await.unwrap();
    for name in ["x".repeat(300), "文".repeat(100)] {
        let mut job = Upload::new(&source, &parent, &name).unwrap();
        job.replace = true;
        drive
            .upload(&mut job, &Default::default(), &Default::default(), |_| {
                Ok(())
            })
            .await
            .unwrap();
    }
}
