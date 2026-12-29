import { eq, gt, sql } from "drizzle-orm";
import { db } from "@/db";
import { shares } from "@/db/schema";
import { LIMITS } from "@/lib/limits";
import { addressHash, cleanup, fail, hashToken, newSecret, readBody } from "@/lib/shares";

export const dynamic = "force-dynamic";

export async function POST(request: Request) {
  const raw = await readBody(request, 8192);
  if (raw === null) return fail(413, "Request body is too large");
  let body: { cipherSize?: unknown; meta?: unknown; ttlSeconds?: unknown };
  try {
    body = JSON.parse(raw.toString("utf8"));
  } catch {
    return fail(400, "Invalid request");
  }
  const { cipherSize, meta, ttlSeconds } = body ?? {};
  if (!Number.isInteger(cipherSize) || (cipherSize as number) < 16) return fail(400, "Invalid size");
  if ((cipherSize as number) > LIMITS.cipherSize) return fail(413, "File is too large to share");
  if (typeof meta !== "string" || meta.length > 2000 || !/^[A-Za-z0-9+/=]+$/.test(meta)) {
    return fail(400, "Invalid metadata");
  }
  if (!Number.isInteger(ttlSeconds)) return fail(400, "Invalid expiry");
  const ttl = Math.min(Math.max(ttlSeconds as number, LIMITS.minTtl), LIMITS.maxTtl);
  const size = cipherSize as number;
  const ipHash = addressHash(request);
  const id = newSecret(16);
  const token = newSecret(32);

  await cleanup();
  const refused = await db.transaction(async (tx) => {
    // Serialise creation so parallel requests cannot slip past the quotas.
    await tx.execute(sql`select pg_advisory_xact_lock(hashtext('stowage-share-create'))`);
    const [mine] = await tx
      .select({
        recent: sql<number>`count(*) filter (where ${shares.createdAt} > now() - interval '1 hour')`.mapWith(Number),
        bytes: sql<number>`coalesce(sum(${shares.cipherSize}), 0)`.mapWith(Number),
      })
      .from(shares)
      .where(eq(shares.ipHash, ipHash));
    if (mine.recent >= LIMITS.perHourPerAddress) return fail(429, "Too many links. Try again later.");
    if (mine.bytes + size > LIMITS.activeBytesPerAddress) return fail(429, "You have too much shared at once");
    const [all] = await tx
      .select({ bytes: sql<number>`coalesce(sum(${shares.cipherSize}), 0)`.mapWith(Number) })
      .from(shares)
      .where(gt(shares.expiresAt, new Date()));
    if (all.bytes + size > LIMITS.totalBytes) return fail(503, "The share server is full");
    await tx.insert(shares).values({
      id,
      tokenHash: hashToken(token),
      meta,
      cipherSize: size,
      ipHash,
      expiresAt: new Date(Date.now() + ttl * 1000),
    });
    return null;
  });
  return refused ?? Response.json({ id, token }, { status: 201 });
}
