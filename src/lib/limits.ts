/** Limits of the share relay. */
export const LIMITS = {
  chunk: 512 * 1024,
  segment: 64 * 1024,
  /** 25 MiB of plaintext plus authentication tags. */
  cipherSize: 25 * 1024 * 1024 + 401 * 16,
  minTtl: 3600,
  maxTtl: 7 * 24 * 3600,
  perHourPerAddress: 10,
  activeBytesPerAddress: 100 * 1024 * 1024,
  totalBytes: 1024 * 1024 * 1024,
  downloads: 100,
  /** Seconds after which an unfinished upload is removed. */
  incompleteAge: 3600,
} as const;
