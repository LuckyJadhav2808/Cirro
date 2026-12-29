#!/usr/bin/env python3
"""Recover a Stowage drive WITHOUT Stowage.

1. In Telegram Desktop open the storage channel, choose "Export chat history",
   tick "Files", raise the size limit to the maximum, and pick the JSON format.
2. pip install cryptography argon2-cffi
3. python3 recover.py path/to/export output-folder

For encrypted drives you are asked for the password or recovery key.
The format is described in docs/FORMAT.md.
"""
import base64, getpass, hashlib, json, os, re, sys

from argon2.low_level import Type, hash_secret_raw
from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.kdf.hkdf import HKDF


def open_sealed(key, aad, text):
    raw = base64.b64decode(text)
    return AESGCM(key).decrypt(raw[:12], raw[12:], aad)


def master_key(enc, secret):
    normal = re.sub(r"[^A-Za-z0-9]", "", secret).upper()
    normal = "-".join(normal[i:i + 4] for i in range(0, len(normal), 4))
    for slot, password in ((enc["password"], secret), (enc["recovery"], normal)):
        if not (8 <= slot["m"] <= 262144 and 1 <= slot["t"] <= 10 and 1 <= slot["p"] <= 4):
            raise SystemExit("unreasonable key settings in descriptor")
        k = hash_secret_raw(password.encode(), base64.b64decode(slot["salt"]), slot["t"],
                            slot["m"], slot["p"], 32, Type.ID)
        try:
            return open_sealed(k, b"stowage/keyslot/v1", slot["wrapped"])
        except Exception:
            continue
    raise SystemExit("Wrong password or recovery key")


def safe_name(name):
    name = re.sub(r'[/\\:*?"<>|\x00-\x1f\u200b-\u200f\u202a-\u202e\u2066-\u2069]', "_", name)
    name = name.strip().rstrip(". ")
    if name in ("", ".", ".."):
        return "unnamed"
    stem, ext = os.path.splitext(name)
    while len((stem + ext).encode()) > 240 and stem:
        stem = stem[:-1]
    return stem + ext


def text_of(message):
    value = message.get("text", "")
    if isinstance(value, list):
        return "".join(p if isinstance(p, str) else p.get("text", "") for p in value)
    return value


def load(export):
    with open(os.path.join(export, "result.json"), encoding="utf-8") as f:
        return sorted(json.load(f)["messages"], key=lambda m: m["id"])


def fold(messages, key):
    nodes, parts = {}, {}

    def commit(f):
        if f["id"] not in nodes:
            nodes[f["id"]] = dict(par=f.get("par", ""), n=f["n"], dir=False, blob=f["blob"], parts=f["parts"])
        elif f.get("rep"):
            nodes[f["id"]].update(blob=f["blob"], parts=f["parts"])

    def inside(node, ancestor):
        seen = set()
        while node and node not in seen:
            if node == ancestor:
                return True
            seen.add(node)
            node = nodes.get(node, {}).get("par", "")
        return False

    for m in messages:
        text, path = text_of(m), m.get("file")
        record = None
        if text.startswith("stw1:"):
            body = text[5:]
            try:
                if body.startswith("e:") and key:
                    record = json.loads(open_sealed(key, b"stowage/record/v1", body[2:]))
                elif not body.startswith("e:") and not key:
                    record = json.loads(body)
            except Exception:
                record = None
        if record is None:
            if path and not text.startswith("stwd:"):  # a file forwarded in by hand
                blob = f"x{m['id']}"
                parts[blob] = {0: dict(path=path, raw=True)}
                commit(dict(id=blob, n=m.get("file_name") or os.path.basename(path), blob=blob, parts=1))
        elif record["t"] in ("part", "file") and path:
            p = record if record["t"] == "part" else record["part"]
            parts.setdefault(p["blob"], {})[p["i"]] = dict(p, path=path, raw=False)
            if record["t"] == "file":
                commit(record["file"])
        elif record["t"] == "ops":
            for op in record["ops"]:
                kind = op["o"]
                if kind == "commit":
                    commit(op)
                elif kind == "mkdir" and op["id"] not in nodes:
                    nodes[op["id"]] = dict(par=op["par"], n=op["n"], dir=True)
                elif kind == "rename" and op["id"] in nodes:
                    nodes[op["id"]]["n"] = op["n"]
                elif kind == "move" and op["id"] in nodes and not inside(op["par"], op["id"]):
                    nodes[op["id"]]["par"] = op["par"]
                elif kind == "trash":
                    for i in op["ids"]:
                        if i in nodes:
                            nodes[i]["trashed"] = op["on"]
                elif kind == "delete":
                    for i in [n for n in nodes if any(inside(n, d) for d in op["ids"])]:
                        del nodes[i]
    return nodes, parts


def write_file(export, node, blob_parts, key, target):
    with open(target + ".part", "wb") as out:
        for i in range(node["parts"]):
            part = blob_parts[i]
            source = os.path.realpath(os.path.join(export, part["path"]))
            if not source.startswith(os.path.realpath(export) + os.sep):
                raise ValueError("file path leaves the export folder")
            digest = hashlib.sha256()
            with open(source, "rb") as f:
                if key and not part["raw"]:
                    info = b"stowage/part/v1" + node["blob"].encode() + i.to_bytes(4, "big")
                    aes = AESGCM(HKDF(hashes.SHA256(), 32, bytes.fromhex(part["salt"]), info).derive(key))
                    total = max(1, -(-part["sz"] // 65520))
                    for segment in range(total):
                        nonce = segment.to_bytes(8, "big") + bytes([0, 0, 0, segment + 1 == total])
                        plain = aes.decrypt(nonce, f.read(65536), info)
                        digest.update(plain)
                        out.write(plain)
                else:
                    while block := f.read(1 << 20):
                        digest.update(block)
                        out.write(block)
            if not part["raw"] and digest.hexdigest() != part["h"]:
                raise ValueError("checksum mismatch")
    os.replace(target + ".part", target)


def main(export, output, secret=None):
    messages = load(export)
    descriptor = next((json.loads(text_of(m)[5:]) for m in messages if text_of(m).startswith("stwd:")), None)
    if not descriptor:
        raise SystemExit("This export has no drive descriptor")
    if descriptor["version"] > 1:
        raise SystemExit("This drive uses a newer format; get a newer recover.py")
    key = None
    if descriptor.get("enc"):
        key = master_key(descriptor["enc"], secret or getpass.getpass("Password or recovery key: "))
    nodes, parts = fold(messages, key)
    paths, used, failed, written = {"": output}, set(), [], 0

    def path_of(node_id, depth=0):
        if node_id not in paths:
            node = nodes.get(node_id)
            if node is None or depth > 200:
                return output
            parent = path_of(node["par"], depth + 1)
            name = safe_name(node["n"])
            stem, ext = os.path.splitext(name)
            candidate, n = os.path.join(parent, name), 1
            while candidate.lower() in used or (not node["dir"] and os.path.exists(candidate)):
                n += 1
                candidate = os.path.join(parent, f"{stem} ({n}){ext}")
            used.add(candidate.lower())
            paths[node_id] = candidate
        return paths[node_id]

    for node_id, node in sorted(nodes.items(), key=lambda kv: kv[0]):
        target = path_of(node_id)
        if node["dir"]:
            os.makedirs(target, exist_ok=True)
            continue
        os.makedirs(os.path.dirname(target), exist_ok=True)
        try:
            write_file(export, node, parts.get(node["blob"], {}), key, target)
            written += 1
        except Exception as error:
            failed.append(f"{node['n']}: {type(error).__name__} {error}")
            if os.path.exists(target + ".part"):
                os.remove(target + ".part")
    print(f"Recovered {written} files into {output} (including items that were in the trash)")
    for line in failed:
        print("FAILED", line)
    return 1 if failed else 0


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    sys.exit(main(sys.argv[1], sys.argv[2], os.environ.get("STOWAGE_SECRET")))
