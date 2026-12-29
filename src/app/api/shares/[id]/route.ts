import { eq } from "drizzle-orm";
import { db } from "@/db";
import { shares } from "@/db/schema";
import { LIMITS } from "@/lib/limits";
import { chunkCount, fail, findLive, findOwned } from "@/lib/shares";

export const dynamic = "force-dynamic";

type Context = { params: Promise<{ id: string }> };

export async function GET(_request: Request, { params }: Context) {
  const share = await findLive((await params).id);
  if (!share?.complete || share.downloads >= LIMITS.downloads) {
    return fail(404, "This link has expired or was revoked");
  }
  return Response.json(
    {
      meta: share.meta,
      cipherSize: share.cipherSize,
      chunks: chunkCount(share.cipherSize),
      expiresAt: share.expiresAt,
    },
    { headers: { "Cache-Control": "no-store" } },
  );
}

/** Revoke a link and delete its data. */
export async function DELETE(request: Request, { params }: Context) {
  const share = await findOwned(request, (await params).id);
  if (!share) return fail(404, "Not found");
  await db.delete(shares).where(eq(shares.id, share.id));
  return new Response(null, { status: 204 });
}
