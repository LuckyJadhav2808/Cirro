import { count, eq } from "drizzle-orm";
import { db } from "@/db";
import { shareChunks, shares } from "@/db/schema";
import { chunkCount, fail, findOwned } from "@/lib/shares";

export const dynamic = "force-dynamic";

export async function POST(request: Request, { params }: { params: Promise<{ id: string }> }) {
  const share = await findOwned(request, (await params).id);
  if (!share) return fail(404, "Not found");
  const [{ stored }] = await db
    .select({ stored: count() })
    .from(shareChunks)
    .where(eq(shareChunks.shareId, share.id));
  if (stored !== chunkCount(share.cipherSize)) return fail(409, "Upload is incomplete");
  await db.update(shares).set({ complete: true }).where(eq(shares.id, share.id));
  return new Response(null, { status: 204 });
}
