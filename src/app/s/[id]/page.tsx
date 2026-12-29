import type { Metadata } from "next";
import Image from "next/image";
import Link from "next/link";
import { Download } from "./download";

export const metadata: Metadata = {
  title: "Shared file · Cirro",
  robots: { index: false, follow: false },
  referrer: "no-referrer",
};

export default async function SharePage({ params }: { params: Promise<{ id: string }> }) {
  const { id } = await params;
  return (
    <main className="mx-auto flex min-h-screen max-w-md flex-col justify-center px-6 py-16">
      <div className="rounded-2xl border border-[var(--border)] bg-[var(--card)] p-8 text-center">
        <Link href="/" className="inline-flex items-center gap-2.5">
          <Image src="/logo.svg" alt="Cirro" width={36} height={36} className="rounded-lg" />
        </Link>
        <h1 className="mt-5 text-2xl font-semibold tracking-tight">Someone shared a file</h1>
        <p className="mt-2.5 text-sm leading-relaxed text-[var(--muted-fg)]">
          Decrypted directly in your browser using the key in this link. Only open files from people you trust.
        </p>
        <Download id={id} />
      </div>
    </main>
  );
}
