// Rust client -> share server -> browser decryption code, then revocation.
// Usage (server running):
//   node --experimental-strip-types scripts/share_e2e.mjs path/to/stowage http://127.0.0.1:3000
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import assert from "node:assert/strict";
import { download } from "../src/lib/share-crypto.ts";

const [binary, server] = process.argv.slice(2);
const work = mkdtempSync(join(tmpdir(), "stowage-share-"));
const cli = spawn(binary, [join(work, "data")], {
  env: { ...process.env, STOWAGE_DEMO_DIR: join(work, "cloud") },
  stdio: ["pipe", "pipe", "inherit"],
});
const lines = createInterface({ input: cli.stdout })[Symbol.asyncIterator]();
async function call(cmd, args = {}) {
  cli.stdin.write(JSON.stringify({ cmd, ...args }) + "\n");
  const reply = JSON.parse((await lines.next()).value);
  if (reply.error) throw new Error(reply.error.message);
  return reply.ok;
}

try {
  const data = randomBytes(3 * 1024 * 1024 + 12345);
  const source = join(work, "photo é.bin");
  writeFileSync(source, data);
  const account = (await call("accounts.add", { demo: true })).id;
  const { channel } = await call("drives.create", { account, name: "S", password: "correct horse battery" });
  const target = { account, channel };
  await call("upload", { ...target, paths: [source] });
  await call("wait");
  const [item] = (await call("ls", target)).items;

  const link = await call("share.create", { ...target, id: item.id, server, ttlHours: 1 });
  const [address, fragment] = link.url.split("#");
  const id = address.split("/").at(-1);
  const result = await download(server, id, fragment);
  assert.equal(result.name, "photo é.bin");
  assert.ok(Buffer.concat(result.parts.map((p) => Buffer.from(p))).equals(data));
  console.log("PASS Rust upload decrypts identically with the browser code");

  const info = await (await fetch(`${server}/api/shares/${id}`)).text();
  assert.ok(!info.includes("photo") && !info.includes(fragment));
  await assert.rejects(download(server, id, randomBytes(32).toString("base64url")));
  console.log("PASS server holds no name or key; a wrong key fails");

  const forbidden = await fetch(`${server}/api/shares/${id}`, { method: "DELETE", headers: { Authorization: "Bearer nope" } });
  assert.equal(forbidden.status, 404);
  const post = (body) => fetch(`${server}/api/shares`, { method: "POST", body: JSON.stringify(body) });
  assert.equal((await post({ cipherSize: 40 * 1024 * 1024, meta: "aGk=", ttlSeconds: 3600 })).status, 413);
  assert.equal((await post({ cipherSize: 100, meta: "<script>", ttlSeconds: 3600 })).status, 400);
  await call("share.revoke", { account, id: link.id });
  assert.equal((await fetch(`${server}/api/shares/${id}`)).status, 404);
  assert.equal((await fetch(`${server}/api/shares/${id}/chunks/0`)).status, 404);
  console.log("PASS wrong token refused, oversize and bad input refused, revoked link is gone");

  let status = 201;
  for (let i = 0; i < 12 && status === 201; i++) {
    status = (await post({ cipherSize: 100, meta: "aGk=", ttlSeconds: 3600 })).status;
  }
  assert.equal(status, 429);
  console.log("PASS rate limit returns 429");
} finally {
  cli.stdin.end();
  rmSync(work, { recursive: true, force: true });
}
