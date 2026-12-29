import {
  boolean,
  customType,
  index,
  integer,
  pgTable,
  primaryKey,
  text,
  timestamp,
} from "drizzle-orm/pg-core";

const bytea = customType<{ data: Buffer }>({ dataType: () => "bytea" });

/** Encrypted share copies. The server never sees keys, names or plaintext. */
export const shares = pgTable(
  "shares",
  {
    id: text("id").primaryKey(),
    tokenHash: text("token_hash").notNull(),
    /** Encrypted file name and size, opaque to the server. */
    meta: text("meta").notNull(),
    cipherSize: integer("cipher_size").notNull(),
    complete: boolean("complete").notNull().default(false),
    downloads: integer("downloads").notNull().default(0),
    /** Keyed hash of the uploader's address, only for rate limiting. */
    ipHash: text("ip_hash").notNull(),
    createdAt: timestamp("created_at", { withTimezone: true }).notNull().defaultNow(),
    expiresAt: timestamp("expires_at", { withTimezone: true }).notNull(),
  },
  (t) => [index("shares_ip").on(t.ipHash, t.createdAt), index("shares_expiry").on(t.expiresAt)],
);

export const shareChunks = pgTable(
  "share_chunks",
  {
    shareId: text("share_id")
      .notNull()
      .references(() => shares.id, { onDelete: "cascade" }),
    idx: integer("idx").notNull(),
    data: bytea("data").notNull(),
  },
  (t) => [primaryKey({ columns: [t.shareId, t.idx] })],
);
