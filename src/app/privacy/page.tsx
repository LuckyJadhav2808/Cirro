import type { Metadata } from "next";
import Image from "next/image";
import Link from "next/link";

export const metadata: Metadata = { title: "Privacy policy · Cirro" };

const sections: [string, string][] = [
  [
    "The apps",
    "Files and sign-in data travel directly between your device and Telegram. The developers receive none of it. The apps contain no analytics, advertising, or crash reporting.",
  ],
  [
    "On your device",
    "The session and drive keys are sealed with a key held by your operating system's secure storage. A local cache of channel records allows offline browsing; for encrypted drives it stays encrypted. Files you open, preview, or keep offline are stored unencrypted on the device until you clear the cache or wipe on logout.",
  ],
  [
    "Telegram",
    "Telegram processes everything stored in your account under its own privacy policy. It can read files and names in unencrypted drives. For encrypted drives it can still see sizes, counts, and times.",
  ],
  [
    "Share links",
    "Creating a link uploads a separately encrypted copy of one file (up to 25 MiB) to the share server. The key is in the part of the link after #, which browsers do not send to the server. The server stores the encrypted data, encrypted name, size, expiry, a download counter, and a keyed hash of your network address used for rate limiting. Its operator and hosting provider can see these, but not the contents or name. Anyone who has the whole link can read the file.",
  ],
  [
    "Retention",
    "Links expire after at most 7 days (24 hours by default) or 100 downloads and can be revoked at any time. Expired and unfinished uploads are deleted when the server next creates a link. Hosting providers may keep their own request logs and backups.",
  ],
  [
    "Removing your data",
    "Revoke links in the app. Log out with “wipe” to delete local data. Delete the storage channels in Telegram to delete stored files.",
  ],
];

export default function Privacy() {
  return (
    <main className="mx-auto max-w-2xl px-6 py-12 sm:py-16">
      <header className="flex items-center justify-between border-b border-[var(--border)] pb-6">
        <Link
          href="/"
          className="inline-flex items-center gap-3 rounded-lg focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-[#2563EB]"
        >
          <Image src="/logo.svg" alt="" width={30} height={30} className="rounded-lg" />
          <span className="text-base font-semibold tracking-tight">Cirro</span>
        </Link>
        <Link
          className="text-sm font-medium text-[#2563EB] underline underline-offset-4 hover:text-[#1D4ED8] focus-visible:rounded focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#2563EB] dark:text-blue-400"
          href="/"
        >
          ← Back
        </Link>
      </header>

      <h1 className="mt-10 text-3xl font-semibold tracking-tight">Privacy policy</h1>
      <p className="mt-2 text-sm text-[var(--muted-fg)]">
        Draft for this pre-release. Whoever runs a public instance must add their name, contact address, and takedown
        process.
      </p>

      <div className="mt-8 space-y-4">
        {sections.map(([title, body]) => (
          <section
            key={title}
            className="rounded-2xl border border-[var(--border)] bg-[var(--card)] p-5"
          >
            <h2 className="text-base font-semibold">{title}</h2>
            <p className="mt-2 text-sm leading-relaxed text-[var(--muted-fg)]">{body}</p>
          </section>
        ))}
      </div>
    </main>
  );
}
