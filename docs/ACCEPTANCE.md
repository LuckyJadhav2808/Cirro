# Real-account acceptance test (not yet run)

This is the "done" criterion. It needs your own phone number and API credentials.
Use an account you can afford to have rate-limited.

```bash
export TG_API_ID=... TG_API_HASH=...        # from https://my.telegram.org
(cd core && cargo build --release)
core/target/release/stowage ~/stowage-a      # type one JSON command per line
```

Device A:

```json
{"cmd":"accounts.add"}
{"cmd":"login.phone","account":"$account","phone":"+..."}
{"cmd":"login.code","account":"$account","code":"12345"}
{"cmd":"drives.create","account":"$account","name":"Acceptance","password":"a long test password"}
{"cmd":"upload","account":"$account","channel":"$channel","paths":["/path/to/batch"]}
{"cmd":"queue.list"}
```

Include a file over 4 GB, many small files, an empty file and non-Latin names.

1. While the large file is uploading, turn the network off for two minutes, then
   on. The task should show `waiting` and resume at the last completed part.
2. Kill the process (`kill -9`), start it again with the same folder, then
   `{"cmd":"wait"}`.
3. Device B (another computer): sign in the same way, `drives.list`,
   `drives.unlock` with the recovery key, `ls`, `preview` a text file and a video
   URL, `download` the batch to a new folder.
4. Compare: `diff -r /path/to/batch /path/to/downloaded/batch` must be silent.
5. In the official app, forward a document into the channel; `sync` and check it
   appears. Export the channel and run `scripts/recover.py` on the export.
6. Revoke the session from the official app; the next command must report
   `signed_out`.

Record upload and download speed, any flood waits and peak memory.
