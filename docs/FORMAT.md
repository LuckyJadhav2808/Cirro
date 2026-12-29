# Storage format, version 1

A drive is one private Telegram broadcast channel. Its `about` text starts with
`stowage:`. All state is a log of messages. **Telegram's message id is the only
ordering**, so every device that reads the channel builds the same tree.

## Messages

| Kind | Where | Text |
| --- | --- | --- |
| Descriptor | first post | `stwd:` + JSON |
| Data part | document caption | `stw1:` + record |
| Operations | text message | `stw1:` + record |
| Anything else with a document | forwarded by the user | imported as a file, id `x<message id>` |

In an encrypted drive a record is `stw1:e:` + base64(`nonce[12] || AES-256-GCM(json)`)
with the drive master key and AAD `stowage/record/v1`. Plain records found in an
encrypted drive are not trusted.

### Descriptor

```json
{"version":1,"drive":"<hex>","name":"Docs",
 "enc":{"password":KEYSLOT,"recovery":KEYSLOT,"sealed_name":"..."}}
```

`enc` is absent for unencrypted drives. When present, `name` is empty.
A KEYSLOT is `{"salt":b64,"m":KiB,"t":passes,"p":lanes,"wrapped":b64}`:
Argon2id (64 MiB, 3 passes) derives a key that opens `wrapped`
(AAD `stowage/keyslot/v1`) to the random 32-byte master key. The recovery key is
160 random bits in base32, hashed in upper case with a dash every 4 characters.

### Records

```json
{"t":"file","file":FILE,"part":PART}      single-part file
{"t":"part", ...PART}                     one part of a larger file
{"t":"ops","at":unixSeconds,"ops":[OP]}
FILE {"id","par","n","sz","mt","blob","parts","rep"?}
PART {"blob","i","sz","h","salt"?}        h = SHA-256 of the plaintext
```

OPs (`o` field): `mkdir{id,par,n}`, `commit FILE`, `rename{id,n}`, `move{id,par}`,
`trash{ids,on}`, `delete{ids}`, `flags{ids,fav,hidden,archived}`,
`tags{id,tags}`, `icon{id,icon}`.

Rules when folding:

- A `commit` or file record for an existing `id` is ignored unless `rep` is true,
  which replaces the content and keeps the previous one as a version.
- A multi-part file exists once its `commit` is posted; parts alone are leftovers.
- A later part with the same `blob` and `i` replaces an earlier one.
- Name clashes get ` (2)`, ` (3)`; moves that would create a cycle are ignored.
- Ids are 1–64 ASCII letters and digits. Names are sanitised on read.
- Copies share a `blob`; data is deleted only when nothing references it.

## Data

A part holds up to 67,092,480 plaintext bytes (1024 segments). On encrypted
drives it is always uploaded as `part.bin` (`application/octet-stream`) so
neither file names nor types leak to Telegram. On unencrypted drives a
single-part file keeps its original sanitized name and MIME type, and a
multi-part file is named `<name>.part001`, `<name>.part002`, etc. Empty files
have `parts: 0` and no data message.

Encrypted parts are a sequence of segments: 65,520 plaintext bytes → 65,536
stored bytes (the last may be shorter).

- key = HKDF-SHA256(ikm = master key, salt = `salt`, info = I)
- I = `"stowage/part/v1" || blob || u32be(part index)`, also used as AAD
- nonce = `u64be(segment) || 00 00 00 || (1 if last segment else 0)`

`salt` is new and random for every upload attempt, so a key and nonce are never
reused for different data.

## Compatibility

Readers refuse a descriptor with a higher `version`. Additive JSON fields may
appear within version 1; unknown record types are ignored. Anything else needs a
new version and a `stw2:` prefix, and new readers must keep reading `stw1:`.

`scripts/recover.py` is an independent reader of this document.

## Known limits

- Deleting or editing operation messages in another app changes history.
  Re-syncing shows the result; the app cannot restore removed operations.
- Every device replays the whole log on a full sync. There are no snapshots yet,
  so a very large library means many history requests and likely flood waits.
- An encrypted drive still reveals message count, sizes and times.
