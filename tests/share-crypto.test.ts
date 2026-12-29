import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { contentKey, fromBase64, openChunk, openMeta, sanitizeFilename } from "../src/lib/share-crypto.ts";

const enc = new TextEncoder();

async function sealMeta(rawKey: Uint8Array<ArrayBuffer>, payload: { n: string; sz: number }): Promise<string> {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const aes = await crypto.subtle.importKey("raw", rawKey, "AES-GCM", false, ["encrypt"]);
  const cipher = new Uint8Array(
    await crypto.subtle.encrypt(
      { name: "AES-GCM", iv, additionalData: enc.encode("stowage/share/meta") },
      aes,
      enc.encode(JSON.stringify(payload)),
    ),
  );
  const out = new Uint8Array(iv.length + cipher.length);
  out.set(iv, 0);
  out.set(cipher, iv.length);
  return Buffer.from(out).toString("base64");
}

async function sealSingleSegment(rawKey: Uint8Array<ArrayBuffer>, plaintext: Uint8Array<ArrayBuffer>): Promise<ArrayBuffer> {
  const info = new Uint8Array([...enc.encode("stowage/part/v1share"), 0, 0, 0, 0]);
  const material = await crypto.subtle.importKey("raw", rawKey, "HKDF", false, ["deriveKey"]);
  const aes = await crypto.subtle.deriveKey(
    { name: "HKDF", hash: "SHA-256", salt: enc.encode("stowage/share"), info },
    material,
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt"],
  );
  const iv = new Uint8Array(12);
  iv[11] = 1; // last segment
  return crypto.subtle.encrypt({ name: "AES-GCM", iv, additionalData: info }, aes, plaintext);
}

describe("share-crypto", () => {
  it("decodes base64url strings without padding", () => {
    const raw = new Uint8Array([0, 1, 2, 253, 254, 255]);
    const b64url = Buffer.from(raw).toString("base64url");
    assert.deepEqual(fromBase64(b64url), raw);
  });

  it("round-trips encrypted metadata", async () => {
    const key = crypto.getRandomValues(new Uint8Array(32));
    const meta = await sealMeta(key, { n: "report.pdf", sz: 1234 });
    const opened = await openMeta(key, meta);
    assert.deepEqual(opened, { n: "report.pdf", sz: 1234 });
  });

  it("rejects metadata decrypted with the wrong key", async () => {
    const keyA = crypto.getRandomValues(new Uint8Array(32));
    const keyB = crypto.getRandomValues(new Uint8Array(32));
    const meta = await sealMeta(keyA, { n: "secret.txt", sz: 42 });
    await assert.rejects(() => openMeta(keyB, meta));
  });

  it("round-trips a single encrypted chunk segment", async () => {
    const key = crypto.getRandomValues(new Uint8Array(32));
    const plaintext = enc.encode("hello encrypted stowage share");
    const sealed = await sealSingleSegment(key, plaintext);
    const content = await contentKey(key);
    const parts = await openChunk(content, sealed, 0, 1);
    assert.equal(parts.length, 1);
    assert.equal(new TextDecoder().decode(parts[0]), "hello encrypted stowage share");
  });

  it("sanitizes unsafe filenames and falls back to download", () => {
    assert.equal(sanitizeFilename("../../evil:name?.txt"), ".._.._evil_name_.txt");
    assert.equal(sanitizeFilename("\u0000\u001f"), "__");
    assert.equal(sanitizeFilename(""), "download");
    assert.equal(sanitizeFilename("a".repeat(250)).length, 200);
  });
});
