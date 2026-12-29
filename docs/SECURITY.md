# Security model

## Protected

- Encrypted drives hide content, file names, folder names, tags and the drive
  name from Telegram and from anyone with access to the account.
- Session keys, drive keys, the transfer queue, share tokens and backup paths are
  sealed with a 256-bit device key held in the OS keystore.
- The local index of an encrypted drive is stored as ciphertext and only built in
  memory after unlock.
- Data from channels is treated as hostile: bounded KDF parameters, validated
  ids, sanitised names, no cycles. Previews never execute content.

## Not protected

- **Unencrypted drives** are readable by Telegram.
- **Plaintext on disk:** downloads, previews of documents/archives, "open in
  another app" copies and offline files are not encrypted at rest. Locking a
  drive clears the preview cache, not offline files or files opened elsewhere.
- **A compromised device** can read anything the app can.
- **The loopback preview server** listens on 127.0.0.1. Each URL has a random
  128-bit token, revoked on lock and logout.
- **API credentials** are compiled into the app and can be extracted. They
  identify the app, not the user, but abuse of them can get the app blocked.
- **No rollback protection:** someone with account access can delete or truncate
  the log. Encryption detects altered data, not missing history.
- Changing a drive password is not implemented.
- The cryptography has **not been independently reviewed**.

## Share relay

Uploaded: an encrypted copy of one file, its encrypted name and size, a lifetime.
The key stays after `#` in the link and is never sent. The operator sees sizes,
times, download counts and a keyed hash of the uploader's address. Whoever has the
full link can read the file. A malicious or compromised operator could serve a
modified download page that steals keys, as with any browser-based decryption.

Abuse limits: 25 MiB per link, 10 links per hour and 100 MiB active per address,
1 GiB total, at most 7 days, 100 downloads, unfinished uploads removed after an
hour. Uploading needs no account, so a public instance also needs an abuse
contact and a takedown process. Set `RATE_LIMIT_SALT`, and run it behind a proxy
that sets `X-Forwarded-For`.
