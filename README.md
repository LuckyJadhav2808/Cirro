# Cirro

A cloud drive that keeps files in private channels on your own Telegram account.
**Unofficial: it uses the Telegram API and is not made or endorsed by Telegram.**

*(Internal crate/package names, FFI symbols, and the `stowage:` / `stw1:` storage format tags remain unchanged for compatibility.)*

**Status: pre-release. It has never connected to a real Telegram account.** Do not
trust it with your only copy of anything.

## Layout

| Path | What |
| --- | --- |
| `core/` | Rust: MTProto (grammers), chunking, AES-256-GCM, index (SQLite FTS5), transfer queue, CLI, C ABI |
| `flutter_app/` | Flutter UI for Android, Windows, macOS, Linux (not `app/`: Next.js would claim that name) |
| `src/` | Next.js + PostgreSQL share-link relay, landing page, privacy policy |
| `scripts/` | Core build, acceptance runs, standalone recovery |
| `docs/` | [Format](docs/FORMAT.md), [security](docs/SECURITY.md), [policies](docs/POLICIES.md), [real-account test](docs/ACCEPTANCE.md), [status](docs/STATUS.md) |

## Build

Needs Rust and Flutter (3.50+). Linux desktop also needs clang, cmake, ninja,
GTK 3, libsecret and libmpv development packages.

1. Register your own credentials at https://my.telegram.org. Users of the app
   never see them. Keep them out of Git.
2. `export TG_API_ID=... TG_API_HASH=...`
3. Desktop: `scripts/build-core.sh`, then `cd flutter_app && flutter run`. For a
   development run set `STOWAGE_CORE_LIB` to the absolute path of the library in
   `core/target/release/`. Release bundles need it copied in (see CI).
4. Android: `ANDROID_NDK_HOME=... scripts/build-core.sh android`, then
   `cd flutter_app && flutter build apk --release`. Signing:
   `flutter_app/android/key.properties` with `storeFile`, `storePassword`,
   `keyAlias`, `keyPassword`; otherwise the build is debug-signed.

Without credentials, **demo mode** works fully on a local folder.

## Test

```bash
cd core && STOWAGE_FAST_KDF=1 cargo test --release
cargo build --release && cd ..
STOWAGE_FAST_KDF=1 python3 scripts/e2e_cli.py core/target/release/stowage
python3 scripts/recover_test.py core/target/release/stowage   # pip: cryptography argon2-cffi
cd flutter_app && flutter test
```

## Design decisions that differ from the brief

- **The channel is an append-only log.** Devices converge by message order, with
  no coordination. A small file costs one message.
- **QR sign-in on a single phone** is not offered; use the phone number. The
  official clients are built to scan login codes, and opening login links from
  other apps is a known phishing route. Not tested here.
- **Share links need a server** and cannot be served from your account without
  handing that server your session. So they are separate small encrypted copies.
- **Mounting as a drive and two-way folder sync** are left out until transfers
  have been proven on real accounts; both can destroy data when wrong.
- **"Better than existing projects" is not yet true.** See docs/STATUS.md.

## Keep another copy

Telegram storage is neither guaranteed nor unlimited. Limits can change and
accounts can be restricted. If this app disappears, `scripts/recover.py` rebuilds
a drive from a Telegram Desktop export.
