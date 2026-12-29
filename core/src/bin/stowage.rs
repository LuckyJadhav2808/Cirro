//! Command-line client over the same core as the app. Used for scripted
//! end-to-end checks against a real account. Reads one JSON command per line.
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::PathBuf;

const HELP: &str = r#"Usage: stowage <data-dir>     (then one JSON command per line on stdin)

  {"cmd":"accounts.add"}                       real account (needs TG_API_ID/TG_API_HASH)
  {"cmd":"accounts.add","demo":true}           local demo account
  {"cmd":"login.phone","account":"A","phone":"+..."}
  {"cmd":"login.code","account":"A","code":"12345"}
  {"cmd":"login.password","account":"A","password":"..."}
  {"cmd":"drives.list","account":"A"}
  {"cmd":"drives.create","account":"A","name":"Docs","password":"optional"}
  {"cmd":"upload","account":"A","channel":1,"paths":["/path"]}
  {"cmd":"queue.list"}        {"cmd":"wait"} blocks until transfers settle
  {"cmd":"ls","account":"A","channel":1}
  {"cmd":"download","account":"A","channel":1,"ids":["..."],"dest":"/path"}

"$account" and "$channel" are replaced by the last ones seen."#;

#[tokio::main]
async fn main() {
    let Some(dir) = std::env::args()
        .nth(1)
        .filter(|a| a != "--help")
        .map(PathBuf::from)
    else {
        println!("{HELP}");
        return;
    };
    if let Err(e) = run(dir).await {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

/// The app keeps this key in the OS keystore. The CLI, a developer tool, keeps
/// it in an owner-only file.
fn device_key(dir: &std::path::Path) -> stowage_core::Result<[u8; 32]> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let path = dir.join("device.key");
    if let Ok(key) = std::fs::read(&path) {
        return key
            .try_into()
            .map_err(|_| stowage_core::Error::Corrupt("bad device key".into()));
    }
    let key = stowage_core::crypto::random::<32>();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(&key)?;
    Ok(key)
}

async fn run(dir: PathBuf) -> stowage_core::Result<()> {
    let key = device_key(&dir)?;
    let app = stowage_core::api::App::init(dir, key).await?;
    let (mut account, mut channel) = (Value::Null, Value::Null);
    if let Ok(Value::Array(list)) = app.call(&json!({"cmd": "accounts.list"})).await
        && let Some(first) = list.first()
    {
        account = first["id"].clone();
    }
    let mut failed = false;
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let mut command: Value = serde_json::from_str(&line)?;
        if command["account"] == "$account" {
            command["account"] = account.clone();
        }
        if command["channel"] == "$channel" {
            channel = match channel {
                Value::Null => app
                    .call(&json!({"cmd": "drives.list", "account": account}))
                    .await?["drives"][0]["channel"]
                    .clone(),
                c => c,
            };
            command["channel"] = channel.clone();
        }
        let response = if command["cmd"] == "wait" {
            loop {
                let list = app.call(&json!({"cmd": "queue.list"})).await?;
                if list["pending"] == 0 {
                    break json!({"ok": list});
                }
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
        } else {
            stowage_core::api::envelope(app.call(&command).await)
        };
        if command["cmd"] == "accounts.add" {
            account = response["ok"]["id"].clone();
        }
        if command["cmd"] == "drives.create" {
            channel = response["ok"]["channel"].clone();
        }
        failed |= !response["error"].is_null();
        println!("{response}");
        std::io::stdout().flush()?;
    }
    if failed {
        std::process::exit(2);
    }
    Ok(())
}
