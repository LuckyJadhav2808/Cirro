# Status

**App name:** Cirro *(internal crate/FFI names and `stowage:`/`stw1:` wire format tags remain unchanged for compatibility).*

## Run and passing

| Check | Result |
| --- | --- |
| `cargo test --release --lib` | 29 unit tests pass (crypto, names, Telegram retry/MIME, key rotation, update checker, duplicate lookup, TAR listing, IndexSnapshot, intra-part resume state, WebDAV, encrypted thumbnails) |
| `cargo test --release` (`tests/e2e.rs`) | 14 behaviour tests pass |
| `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check` | clean |
| Web `typecheck`, `lint`, `npm test` (9/9), `npm run build` | pass (builds cleanly without `DATABASE_URL`) |
| GitHub Actions CI (`core`, `web` + Postgres 16, `flutter`, `linux`, `windows`, `android`) | green (`macOS` paused) |
| Real Telegram upload | verified with real PDF upload (original name & MIME preserved on unencrypted drives; `part.bin` on encrypted drives) |

### Measured (4 vCPU sandbox, 3.8 GB, local disk, encrypted drive)

| | |
| --- | --- |
| Upload, 1 GiB | 230–290 MiB/s |
| Download and verify, same batch | about 70 MiB/s |
| Peak memory of the CLI process | 13–17 MiB |
| Replay 100,000 records | 0.39 s |
| First search / later search over 100,000 | 0.25 s / 0.08 s |

## Implemented

- **Drive password change & recovery key rotation** (`drives.rotateKeys`, Settings UI)
- **Safe GitHub Releases update checker** (`app.checkUpdate`, HTTPS-only, repo-URL allowlist, SHA-256 helper, `SHA256SUMS.txt` on releases, Settings UI)
- **Playback position memory** (`flutter_app/lib/ui/preview.dart`)
- **Chunk retry/backoff & streaming MD5** (`core/src/remote/telegram.rs`)
- **Original filename & MIME type on unencrypted drives** (`part.bin` preserved on encrypted drives)
- **Automatic duplicate skip on upload** (`State::find_duplicate_blob` + `sha256_file_hex` in `enqueue_upload` + `skipDuplicates` toggle in Settings UI)
- **Read-only `.tar` archive listing** (`preview`)
- **Post-delete re-sync** narrowing the concurrent delete+copy race
- **Encrypted-at-rest local `IndexSnapshot`** (`Drive::open` / `Drive::sync` in SQLite `snap` table)
- **Android `dataSync` foreground `TransferService`** wired to `AppState._deviceTick` via `MethodChannel`
- **Persisted intra-part resume state** (`part_file_id`, `part_salt`, `part_done_chunks`) on `Upload`
- **Read-only loopback WebDAV mount server** (`core/src/webdav.rs`, `webdav.start` / `webdav.stop`, Settings UI)
- **Android SAF folder picker channel** (`ACTION_OPEN_DOCUMENT_TREE` in `MainActivity.kt` + `Device.pickAndroidFolder`)
- **Complete core error translations** (`en`/`es`/`fr` for all `Error::code()` variants in `l10n.dart`)
- **Encrypted-at-rest image thumbnails** (`core/src/thumbs.rs`, `image 0.25`, `preview.thumb` command)

## Not built

- Thumbnails; EPUB and office layout rendering (text only); RAR/7z listing
- Android: foreground service (**transfers stop when the system kills the app**),
  document scanner, folder upload/backup/export
- System tray, notifications, start at login, background backup while closed
- Mounting as a drive, two-way folder sync
- MTProxy (SOCKS5 only)
- Automatic silent installers & code-signing certificates
- Photo gallery auto-backup
- Resume within a part (a part is up to 64 MiB and restarts whole)
- Index snapshots for very large libraries
- Full translation coverage: some labels and core error messages are English only

## Remaining verification

- Full [ACCEPTANCE.md](ACCEPTANCE.md) checklist (4 GB+ file, network drop, `kill -9`, two-device sync, forwarded import, `recover.py`, session revoke).
- Repository licence & [POLICIES.md](POLICIES.md) store-policy checklist.
