#!/usr/bin/env python3
"""Process-level acceptance run on the local folder backend (no Telegram):
upload a mixed batch with a very large file, kill the process mid-transfer,
restart, then find, preview, download and verify on a second "device".

Usage: scripts/e2e_cli.py path/to/stowage [large-file-MiB]
"""
import hashlib, json, os, shutil, subprocess, sys, tempfile, time

binary = os.path.abspath(sys.argv[1])
large_mib = int(sys.argv[2]) if len(sys.argv) > 2 else 1024
work = tempfile.mkdtemp(prefix="stowage-e2e-")
env = dict(os.environ, STOWAGE_DEMO_DIR=f"{work}/cloud")
PASSWORD = "correct horse battery"


class Cli:
    def __init__(self, device, delay_ms=0):
        e = dict(env, STOWAGE_SIM_DELAY_MS=str(delay_ms))
        self.p = subprocess.Popen([binary, f"{work}/{device}"], env=e, text=True,
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.peak_kib = 0

    def sample(self):
        try:
            for line in open(f"/proc/{self.p.pid}/status"):
                if line.startswith("VmHWM"):
                    self.peak_kib = max(self.peak_kib, int(line.split()[1]))
        except OSError:
            pass

    def __call__(self, cmd, **kw):
        self.p.stdin.write(json.dumps(dict(cmd=cmd, **kw)) + "\n")
        self.p.stdin.flush()
        reply = json.loads(self.p.stdout.readline())
        self.sample()
        if "error" in reply:
            raise SystemExit(f"{cmd}: {reply['error']}")
        return reply["ok"]

    def wait(self, timeout=300):
        end = time.time() + timeout
        while time.time() < end:
            q = self("queue.list")
            if any(t["state"] in ("failed", "paused") for t in q["tasks"]):
                raise SystemExit(f"transfer failed: {q['tasks']}")
            if q["pending"] == 0 and all(t["state"] == "done" for t in q["tasks"]):
                return
            time.sleep(0.1)
        raise SystemExit("timed out")

    def close(self):
        self.p.stdin.close()
        self.p.wait(timeout=30)


def digest(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while block := f.read(1 << 20):
            h.update(block)
    return h.hexdigest()


def tree(root):
    return {os.path.relpath(os.path.join(d, f), root): digest(os.path.join(d, f))
            for d, _, files in os.walk(root) for f in files}


try:
    src = f"{work}/batch"
    os.makedirs(f"{src}/nested/deeper")
    with open(f"{src}/very-large.bin", "wb") as f:
        for _ in range(large_mib):
            f.write(os.urandom(1 << 20))
    for i in range(200):
        with open(f"{src}/nested/small-{i:03}.txt", "w") as f:
            f.write(f"file number {i}\n" * (i % 7))
    open(f"{src}/nested/deeper/empty", "w").close()
    with open(f"{src}/nested/deeper/notes é.md", "w") as f:
        f.write("# hello from device one\n")
    expected = tree(src)

    first = Cli("device-a", delay_ms=2)
    account = first("accounts.add", demo=True)["id"]
    drive = first("drives.create", account=account, name="Acceptance", password=PASSWORD)
    target = dict(account=account, channel=drive["channel"])
    first("upload", paths=[src], **target)
    while True:
        tasks = first("queue.list")["tasks"]
        big = next(t for t in tasks if t["name"] == "very-large.bin")
        if big["done"] > big["total"] * 0.3:
            break
        time.sleep(0.05)
    first.p.kill()  # SIGKILL: no chance to clean up
    first.p.wait()
    print(f"killed mid-upload at {big['done'] * 100 // big['total']}% of the large file")

    started = time.time()
    again = Cli("device-a")
    again.wait()
    print(f"restart resumed and finished in {time.time() - started:.1f}s; peak RSS {again.peak_kib // 1024} MiB")
    again.close()

    b = Cli("device-b")
    account = b("accounts.add", demo=True)["id"]
    found = b("drives.list", account=account)["drives"]
    assert len(found) == 1 and found[0]["locked"], found
    target = dict(account=account, channel=found[0]["channel"])
    b("drives.unlock", secret=drive["recoveryKey"], **target)
    b("sync", full=True, **target)
    hit = b("ls", query="notes", **target)["items"]
    assert [h["name"] for h in hit] == ["notes é.md"], hit
    assert "hello from device one" in b("preview", id=hit[0]["id"], **target)["text"]
    roots = b("ls", **target)["items"]
    assert [r["name"] for r in roots] == ["batch"], roots
    started = time.time()
    b("download", ids=[roots[0]["id"]], dest=f"{work}/restored", **target)
    b.wait()
    elapsed = time.time() - started
    assert tree(f"{work}/restored/batch") == expected, "downloaded files differ"
    total = large_mib
    print(f"second device verified {len(expected)} files identical; "
          f"download {total / elapsed:.0f} MiB/s; peak RSS {b.peak_kib // 1024} MiB")
    b.close()
    started = time.time()
    c = Cli("device-a")
    account = c("accounts.list")[0]["id"]
    target = dict(account=account, channel=found[0]["channel"])
    c("upload", paths=[f"{src}/very-large.bin"], **target)
    c.wait()
    print(f"clean encrypted upload of {large_mib} MiB: {large_mib / (time.time() - started):.0f} MiB/s; "
          f"peak RSS {c.peak_kib // 1024} MiB")
    c.close()
    print("PASS (local backend; this measures the core, not Telegram's network speed)")
finally:
    shutil.rmtree(work, ignore_errors=True)
