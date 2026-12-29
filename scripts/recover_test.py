#!/usr/bin/env python3
"""Check recover.py against data written by the real core, converted to the
layout of a Telegram Desktop JSON export (simulated; not a real export).

Usage: scripts/recover_test.py path/to/stowage
"""
import glob, json, os, shutil, subprocess, sys, tempfile

here = os.path.dirname(os.path.abspath(__file__))
binary = os.path.abspath(sys.argv[1])
work = tempfile.mkdtemp(prefix="stowage-recover-")
try:
    for password in (None, "correct horse battery"):
        shutil.rmtree(work, ignore_errors=True)
        src = f"{work}/src/docs"
        os.makedirs(f"{src}/inner")
        with open(f"{src}/big.bin", "wb") as f:
            f.write(os.urandom(70 * 1024 * 1024))  # spans two parts
        with open(f"{src}/inner/notes é.txt", "w") as f:
            f.write("recover me\n")
        open(f"{src}/inner/empty", "w").close()
        create = {"cmd": "drives.create", "account": "$account", "name": "R"}
        if password:
            create["password"] = password
        commands = [{"cmd": "accounts.add", "demo": True}, create,
                    {"cmd": "upload", "account": "$account", "channel": "$channel", "paths": [src]},
                    {"cmd": "wait"}]
        env = dict(os.environ, STOWAGE_DEMO_DIR=f"{work}/cloud")
        subprocess.run([binary, f"{work}/data"], input="".join(json.dumps(c) + "\n" for c in commands),
                       text=True, env=env, check=True, capture_output=True, timeout=120)

        channel = glob.glob(f"{work}/cloud/*")[0]
        export = f"{work}/export"
        os.makedirs(f"{export}/files")
        messages = []
        for path in glob.glob(f"{channel}/*.msg"):
            number = int(os.path.basename(path)[:-4])
            with open(path) as f:
                stored = json.load(f)
            message = {"id": number, "type": "message", "text": stored["text"]}
            if stored["doc"]:
                shutil.copy(f"{channel}/{number}.bin", f"{export}/files/part ({number}).bin")
                message["file"] = f"files/part ({number}).bin"
                message["file_name"] = stored["doc"][1]
            messages.append(message)
        with open(f"{export}/result.json", "w") as f:
            json.dump({"name": "drive", "messages": messages}, f)

        out = f"{work}/out"
        run_env = dict(os.environ, STOWAGE_SECRET=password or "")
        subprocess.run([sys.executable, f"{here}/recover.py", export, out], env=run_env, check=True, timeout=120)
        subprocess.run(["diff", "-r", src, f"{out}/docs"], check=True)
        print(f"PASS ({'encrypted' if password else 'plain'} drive)")
finally:
    shutil.rmtree(work, ignore_errors=True)
