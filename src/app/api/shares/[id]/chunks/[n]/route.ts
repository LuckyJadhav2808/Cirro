import { and, eq, sql } from "drizzle-orm";
import { db } from "@/db";
import { shareChunks, shares } from "@/db/schema";
import { LIMITS } from "@/lib/limits";
import { chunkCount, fail, findLive, findOwned, readBody } from "@/lib/shares";

export const dynamic = "force-dynamic";

type Context = { params: Promise<{ id: string; n: string }> };

const parseIndex = (n: string) => (/^\d{1,4}$/.test(n) ? Number(n) : -1);

export async function PUT(request: Request, { params }: Context) {
  const { id, n } = await params;
  const share = await findOwned(request, id);
  if (!share) return fail(404, "Not found");
  if (share.complete) return fail(409, "This share is already complete");
  const index = parseIndex(n);
  if (index < 0 || index >= chunkCount(share.cipherSize)) return fail(400, "Invalid chunk");
  const expected = Math.min(LIMITS.chunk, share.cipherSize - index * LIMITS.chunk);
  const data = await readBody(request, expected);
  if (data?.length !== expected) return fail(400, "Wrong chunk size");
  await db
    .insert(shareChunks)
    .values({ shareId: id, idx: index, data })
    .onConflictDoUpdate({ target: [shareChunks.shareId, shareChunks.idx], set: { data } });
  return new Response(null, { status: 204 });
}

export async function GET(_request: Request, { params }: Context) {
  const { id, n } = await params;
  const share = await findLive(id);
  const index = parseIndex(n);
  if (!share?.complete || index < 0 || share.downloads >= LIMITS.downloads) return fail(404, "Not found");
  const [row] = await db
    .select({ data: shareChunks.data })
    .from(shareChunks)
    .where(and(eq(shareChunks.shareId, id), eq(shareChunks.idx, index)));
  if (!row) return fail(404, "Not found");
  if (index === chunkCount(share.cipherSize) - 1) {
    // Atomically claim a download slot so concurrent requests cannot exceed LIMITS.downloads.
    const claimed = await db
      .update(shares)
      .set({ downloads: sql`${shares.downloads} + 1` })
      .where(and(eq(shares.id, id), sql`${shares.downloads} < ${LIMITS.downloads}`))
      .returning({ downloads: shares.downloads });
    if (claimed.length === 0) return fail(404, "Not found");
  }
  return new Response(new Uint8Array(row.data), {
    headers: { "Content-Type": "application/octet-stream", "Cache-Control": "no-store" },
  });
}
