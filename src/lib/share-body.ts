import { LIMITS } from "./limits.ts";

export const chunkCount = (cipherSize: number) => Math.ceil(cipherSize / LIMITS.chunk);

export const isValidShareId = (id: string) => /^[A-Za-z0-9_-]{16,32}$/.test(id);

/** Read a body without ever buffering more than `max` bytes. */
export async function readBody(request: Request, max: number): Promise<Buffer | null> {
  const reader = request.body?.getReader();
  if (!reader) return Buffer.alloc(0);
  const parts: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return Buffer.concat(parts);
    total += value.byteLength;
    if (total > max) {
      await reader.cancel();
      return null;
    }
    parts.push(value);
  }
}
