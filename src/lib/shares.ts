import { createHash, createHmac, randomBytes, timingSafeEqual } from "node:crypto";
import { and, eq, gt, lt, or, sql } from "drizzle-orm";
import { db } from "@/db";
import { shares } from "@/db/schema";
import { LIMITS } from "./limits";
import { chunkCount, isValidShareId, readBody } from "./share-body";

export { chunkCount, isValidShareId, readBody };

export const fail = (status: number, error: string) => Response.json({ error }, { status });

const sha256 = (value: string) => createHash("sha256").update(value).digest("hex");

export const newSecret = (bytes: number) => randomBytes(bytes).toString("base64url");
export const hashToken = sha256;

/**
 * The last X-Forwarded-For entry is the one added by the nearest proxy. Deploy
 * behind a proxy that sets it; the global quota is the backstop otherwise.
 */
export function addressHash(request: Request): string {
  const forwarded = request.headers.get("x-forwarded-for")?.split(",").at(-1)?.trim();
  const salt = process.env.RATE_LIMIT_SALT ?? process.env.DATABASE_URL ?? "stowage";
  return createHmac("sha256", salt).update(forwarded || "direct").digest("hex").slice(0, 32);
}

/** Remove expired shares and abandoned uploads. */
export async function cleanup() {
  await db
    .delete(shares)
    .where(
      or(
        lt(shares.expiresAt, new Date()),
        and(
          eq(shares.complete, false),
          lt(shares.createdAt, sql`now() - make_interval(secs => ${LIMITS.incompleteAge})`),
        ),
      ),
    );
}

export async function findLive(id: string) {
  if (!isValidShareId(id)) return undefined;
  const [row] = await db
    .select()
    .from(shares)
    .where(and(eq(shares.id, id), gt(shares.expiresAt, new Date())));
  return row;
}

/** The share, if the request carries its owner token. */
export async function findOwned(request: Request, id: string) {
  const token = request.headers.get("authorization")?.replace(/^Bearer /, "") ?? "";
  const row = await findLive(id);
  if (!row) return undefined;
  const given = Buffer.from(sha256(token));
  return timingSafeEqual(given, Buffer.from(row.tokenHash)) ? row : undefined;
}

