"use client";

import { useState } from "react";
import { download } from "@/lib/share-crypto";

export function Download({ id }: { id: string }) {
  const [status, setStatus] = useState("");
  const [progress, setProgress] = useState<number | null>(null);
  const [error, setError] = useState(false);
  const [busy, setBusy] = useState(false);

  async function save() {
    setBusy(true);
    setError(false);
    setProgress(0);
    setStatus("Downloading…");
    try {
      const { name, parts } = await download("", id, window.location.hash.slice(1), (f) => {
        const pct = Math.round(f * 100);
        setProgress(pct);
        setStatus(`Downloading… ${pct}%`);
      });
      // Always saved as a download, never rendered in this page.
      const url = URL.createObjectURL(new Blob(parts, { type: "application/octet-stream" }));
      const anchor = document.createElement("a");
      anchor.href = url;
      anchor.download = name;
      anchor.click();
      setTimeout(() => URL.revokeObjectURL(url), 60_000);
      setProgress(100);
      setStatus(`Saved “${name}”.`);
    } catch (err) {
      setError(true);
      setProgress(null);
      setStatus(err instanceof Error && err.message ? err.message : "Could not decrypt this file.");
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <button
        onClick={save}
        disabled={busy}
        className="mt-6 w-full cursor-pointer rounded-xl bg-[#2563EB] px-6 py-3 text-sm font-medium text-white transition-colors duration-200 hover:bg-[#1D4ED8] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#2563EB] disabled:cursor-not-allowed disabled:opacity-60"
      >
        {busy ? "Decrypting…" : "Decrypt and download"}
      </button>

      {progress !== null && (
        <div
          className="mt-4 h-2 w-full overflow-hidden rounded-full bg-[var(--muted)]"
          role="progressbar"
          aria-valuenow={progress}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-label="Download progress"
        >
          <div
            className="h-full bg-[#2563EB] transition-all duration-150 dark:bg-blue-400"
            style={{ width: `${progress}%` }}
          />
        </div>
      )}

      <p
        role="status"
        aria-live="polite"
        className={`mt-4 min-h-6 text-sm ${
          error ? "text-red-700 dark:text-red-400" : "text-[var(--muted-fg)]"
        }`}
      >
        {status}
      </p>
    </>
  );
}
