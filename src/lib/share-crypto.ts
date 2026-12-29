/** Browser-side decryption of share links (mirrors core/src/share.rs). */
const SEGMENT = 64 * 1024;
const encoder = new TextEncoder();

export function fromBase64(text: string): Uint8Array<ArrayBuffer> {
  const normal = text.replace(/-/g, "+").replace(/_/g, "/");
  return Uint8Array.from(atob(normal), (c) => c.charCodeAt(0));
}

export async function openMeta(key: Uint8Array<ArrayBuffer>, meta: string): Promise<{ n: string; sz: number }> {
  const sealed = fromBase64(meta);
  const aes = await crypto.subtle.importKey("raw", key, "AES-GCM", false, ["decrypt"]);
  const plain = await crypto.subtle.decrypt(
    { name: "AES-GCM", iv: sealed.slice(0, 12), additionalData: encoder.encode("stowage/share/meta") },
    aes,
    sealed.slice(12),
  );
  return JSON.parse(new TextDecoder().decode(plain));
}

export async function contentKey(key: Uint8Array<ArrayBuffer>) {
  const info = new Uint8Array([...encoder.encode("stowage/part/v1share"), 0, 0, 0, 0]);
  const material = await crypto.subtle.importKey("raw", key, "HKDF", false, ["deriveKey"]);
  const aes = await crypto.subtle.deriveKey(
    { name: "HKDF", hash: "SHA-256", salt: encoder.encode("stowage/share"), info },
    material,
    { name: "AES-GCM", length: 256 },
    false,
    ["decrypt"],
  );
  return { aes, info };
}

/** Decrypt one stored chunk; `first` is the index of its first segment. */
export async function openChunk(
  content: Awaited<ReturnType<typeof contentKey>>,
  chunk: ArrayBuffer,
  first: number,
  totalSegments: number,
): Promise<ArrayBuffer[]> {
  const out: ArrayBuffer[] = [];
  for (let at = 0, segment = first; at < chunk.byteLength; at += SEGMENT, segment++) {
    const iv = new Uint8Array(12);
    new DataView(iv.buffer).setBigUint64(0, BigInt(segment));
    iv[11] = segment + 1 === totalSegments ? 1 : 0;
    out.push(
      await crypto.subtle.decrypt(
        { name: "AES-GCM", iv, additionalData: content.info },
        content.aes,
        chunk.slice(at, at + SEGMENT),
      ),
    );
  }
  return out;
}

/** The name came from someone else: keep it a plain file name. */
export function sanitizeFilename(raw: string): string {
  return raw.replace(/[\p{Cc}\p{Cf}/\\:*?"<>|]/gu, "_").slice(0, 200) || "download";
}

export async function download(
  base: string,
  id: string,
  fragment: string,
  progress: (fraction: number) => void = () => {},
) {
  const key = fromBase64(fragment);
  if (key.length !== 32) throw new Error("The link is incomplete: its key is missing.");
  const info = await fetch(`${base}/api/shares/${id}`);
  if (!info.ok) throw new Error("This link has expired or was revoked.");
  const { meta, cipherSize, chunks } = await info.json();
  const { n } = await openMeta(key, meta);
  const content = await contentKey(key);
  const parts: ArrayBuffer[] = [];
  for (let i = 0; i < chunks; i++) {
    const response = await fetch(`${base}/api/shares/${id}/chunks/${i}`);
    if (!response.ok) throw new Error("The download was interrupted.");
    parts.push(
      ...(await openChunk(content, await response.arrayBuffer(), i * 8, Math.ceil(cipherSize / SEGMENT))),
    );
    progress((i + 1) / chunks);
  }
  const name = sanitizeFilename(n);
  return { name, parts };
}
