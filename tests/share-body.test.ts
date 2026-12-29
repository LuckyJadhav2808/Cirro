import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { readBody } from "../src/lib/share-body.ts";
import { LIMITS } from "../src/lib/limits.ts";

describe("readBody", () => {
  it("reads a body within the limit", async () => {
    const req = new Request("http://localhost/test", {
      method: "POST",
      body: "hello",
    });
    const result = await readBody(req, 10);
    assert.equal(result?.toString("utf8"), "hello");
  });

  it("returns null when body exceeds max bytes", async () => {
    const req = new Request("http://localhost/test", {
      method: "POST",
      body: "x".repeat(100),
    });
    const result = await readBody(req, 10);
    assert.equal(result, null);
  });

  it("returns empty buffer when body is missing", async () => {
    const req = new Request("http://localhost/test", { method: "POST" });
    const result = await readBody(req, 10);
    assert.equal(result?.length, 0);
  });
});

describe("LIMITS", () => {
  it("keeps segment smaller than chunk and positive download cap", () => {
    assert.equal(LIMITS.chunk % LIMITS.segment, 0);
    assert.ok(LIMITS.downloads > 0);
    assert.ok(LIMITS.cipherSize > 25 * 1024 * 1024);
  });
});
