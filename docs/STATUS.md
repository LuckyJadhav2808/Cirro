# Status

## Run and passing

| Check | Result |
| --- | --- |
| `cargo test --release` | 5 unit + 14 behaviour tests pass |
| `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check` | clean |
| `scripts/e2e_cli.py` (1 GiB + 202 small files, `kill -9` mid-upload) | resumed; 203 files identical on a second data directory |
| `scripts/recover_test.py` | plain and encrypted drives recovered from a **simulated** export |
| `flutter test` | 8 pass, including one driving the real Rust library over FFI |
| `scripts/share_e2e.mjs` | Rust upload opens with the browser decryption code; revocation, limits, rate limit |
| Android **debug** APK, arm64 | builds with the Rust core and plugins, 16 KB aligned; never installed or launched. Release APK ran out of memory in this sandbox |
| Web typegen, `tsc`, production build, health check | pass |

All of these use the **local folder backend** or a fake core. None talks to Telegram.

### Measured (4 vCPU sandbox, 3.8 GB, local disk, encrypted drive)

| | |
| --- | --- |
| Upload, 1 GiB | 230–290 MiB/s |
| Download and verify, same batch | about 70 MiB/s |
| Peak memory of the CLI process | 13–17 MiB |
| Replay 100,000 records | 0.39 s |
| First search / later search over 100,000 | 0.25 s / 0.08 s |

These measure the core's own overhead. Telegram speed, which will be far lower,
is unmeasured. Flutter UI memory is unmeasured.

## Written but never run

- The whole Telegram backend: it compiles against grammers 0.12 and nothing more.
  Login (code, QR, 2FA), channel creation and discovery, upload, download,
  datacenter moves, expired references, flood waits, forwarding, proxy.
- The app on any real device or desktop: secure storage, biometrics, drag and
  drop, video, PDF, sharing, camera, share-menu intake, right-click, shortcuts.
- CI workflow; desktop builds; Android release build.

## Not built

- Thumbnails; EPUB and office layout rendering (text only); RAR/7z/tar listing
- Android: foreground service (**transfers stop when the system kills the app**),
  document scanner, folder upload/backup/export
- System tray, notifications, start at login, background backup while closed
- Mounting as a drive, two-way folder sync
- MTProxy (SOCKS5 only), drive password change, choosing a new recovery key
- Automatic updates, signed installers, diagnostics (none are collected)
- Playback position memory, photo gallery backup, content-based duplicate skip
- Resume within a part (a part is up to 64 MiB and restarts whole)
- Index snapshots for very large libraries
- Full translation coverage: some labels and core error messages are English only

## Compared with existing projects

Looked at through their public pages only, not installed: the archived
[mgilangjanuar/teledrive](https://github.com/mgilangjanuar/teledrive) (web,
needs a server), [Teldrive](https://tgdrive.github.io/teldrive/) (self-hosted,
rclone) and [Mahmud0808/TeleDrive](https://mahmud0808.github.io/TeleDrive/)
(Android and desktop). The last is the closest and already ships much of this
brief, plus things missing here: photo auto-backup, resume-where-you-left-off,
desktop tray backup, Android TV. It asks users for API credentials, which this
design avoids. No speed comparison has been made.

## Known weak points to test first

1. Telegram history pagination and dialog scanning in `remote/telegram.rs`.
2. Flood waits longer than 60 s during a part upload restart that part.
3. "Copy to another drive" downloads and re-uploads, blocking until staged, and
   leaves staging files until the cache is cleared.
4. Two devices deleting and copying the same file in the same instant could
   remove data the copy needs.
