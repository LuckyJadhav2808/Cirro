import Image from "next/image";
import Link from "next/link";

const features = [
  {
    title: "Your account, your channels",
    body: "Files live in private broadcast channels on your own Telegram account. No intermediary server ever touches your library.",
    icon: (
      <svg className="h-5 w-5" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
        <path d="M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9Z" />
      </svg>
    ),
  },
  {
    title: "Built to resume",
    body: "Uploads and downloads are split into parts, survive restarts and disconnects, and verify with SHA-256 before keeping.",
    icon: (
      <svg className="h-5 w-5" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
        <path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8" />
        <path d="M3 3v5h5" />
      </svg>
    ),
  },
  {
    title: "Per-drive encryption",
    body: "Contents, file names, folder names, and tags are sealed with AES-256-GCM and a recovery key. Password and key rotation supported.",
    icon: (
      <svg className="h-5 w-5" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
        <rect width="18" height="11" x="3" y="11" rx="2" ry="2" />
        <path d="M7 11V7a5 5 0 0 1 10 0v4" />
      </svg>
    ),
  },
  {
    title: "Documented & recoverable",
    body: "Openly specified append-only log format. Rebuild your index from any channel or recover files from a Telegram Desktop export.",
    icon: (
      <svg className="h-5 w-5" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
        <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
        <path d="M14 2v6h6" />
        <path d="m9 15 2 2 4-4" />
      </svg>
    ),
  },
];

const relayLimits = [
  ["Max file size", "25 MiB encrypted"],
  ["Default / max expiry", "24 h / 7 days"],
  ["Download cap", "100 per link"],
  ["Decryption", "Browser-side (# key)"],
];

export default function Home() {
  return (
    <main className="mx-auto max-w-4xl px-6 py-12 sm:py-16">
      <header className="flex items-center justify-between border-b border-[var(--border)] pb-6">
        <Link
          href="/"
          className="inline-flex items-center gap-3 rounded-lg focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-[#2563EB]"
        >
          <Image src="/logo.svg" alt="" width={34} height={34} priority className="rounded-lg" />
          <span className="text-lg font-semibold tracking-tight">Cirro</span>
        </Link>
        <nav aria-label="Primary" className="flex items-center gap-5 text-sm">
          <Link
            href="/privacy"
            className="font-medium text-[var(--muted-fg)] transition-colors hover:text-[var(--fg)] focus-visible:rounded focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-[#2563EB]"
          >
            Privacy
          </Link>
        </nav>
      </header>

      <section className="mt-12 sm:mt-16">
        <div className="inline-flex items-center gap-2 rounded-full border border-blue-200 bg-blue-50 px-3 py-1 text-xs font-medium text-blue-800 dark:border-blue-900 dark:bg-blue-950/60 dark:text-blue-200">
          <span className="h-1.5 w-1.5 rounded-full bg-amber-500" aria-hidden="true" />
          Pre-release · not yet tested on a real Telegram account
        </div>

        <h1 className="mt-5 max-w-2xl text-4xl font-semibold tracking-tight sm:text-5xl">
          Your cloud drive, resting inside your own Telegram.
        </h1>
        <p className="mt-4 max-w-xl text-base leading-relaxed text-[var(--muted-fg)] sm:text-lg">
          Cirro is a calm, cross-platform vault for Windows, macOS, Linux, and Android. Optional end-to-end encryption,
          resumable transfers, and a documented format you can always recover.
        </p>
      </section>

      <ul className="mt-12 grid gap-4 sm:grid-cols-2">
        {features.map(({ title, body, icon }) => (
          <li
            key={title}
            className="rounded-2xl border border-[var(--border)] bg-[var(--card)] p-6 transition-colors duration-200 hover:border-blue-300 dark:hover:border-blue-800"
          >
            <div className="inline-flex h-10 w-10 items-center justify-center rounded-xl bg-[var(--muted)] text-[#2563EB] dark:text-blue-400">
              {icon}
            </div>
            <h2 className="mt-4 text-base font-semibold tracking-tight">{title}</h2>
            <p className="mt-2 text-sm leading-relaxed text-[var(--muted-fg)]">{body}</p>
          </li>
        ))}
      </ul>

      <section className="mt-10 rounded-2xl border border-amber-200 bg-amber-50/90 p-5 text-amber-950 dark:border-amber-900/60 dark:bg-amber-950/40 dark:text-amber-100">
        <h2 className="text-sm font-semibold">Keep another copy of important files</h2>
        <p className="mt-1.5 text-sm leading-relaxed">
          Telegram storage is neither guaranteed nor unlimited. Limits can change and accounts can be restricted. Do
          not rely on Cirro as your only backup.
        </p>
      </section>

      <section className="mt-12 rounded-2xl border border-[var(--border)] bg-[var(--card)] p-6 sm:p-8">
        <h2 className="text-base font-semibold tracking-tight">Encrypted share-link relay</h2>
        <p className="mt-2 max-w-2xl text-sm leading-relaxed text-[var(--muted-fg)]">
          This site relays encrypted single-file share links. Apps are built from source; no signed installers are
          published yet. This website never asks for your phone number, login code, or Telegram session.
        </p>
        <dl className="mt-6 grid grid-cols-2 gap-3 sm:grid-cols-4">
          {relayLimits.map(([label, value]) => (
            <div
              key={label}
              className="rounded-xl border border-[var(--border)] bg-[var(--bg)] px-4 py-3"
            >
              <dt className="text-xs text-[var(--muted-fg)]">{label}</dt>
              <dd className="mt-1 text-sm font-semibold">{value}</dd>
            </div>
          ))}
        </dl>
      </section>

      <footer className="mt-14 flex flex-col gap-3 border-t border-[var(--border)] pt-6 text-sm text-[var(--muted-fg)] sm:flex-row sm:items-center sm:justify-between">
        <p>Cirro is unofficial, uses the Telegram API, and is not made or endorsed by Telegram.</p>
        <Link
          className="shrink-0 font-medium text-[#2563EB] underline underline-offset-4 transition-colors hover:text-[#1D4ED8] focus-visible:rounded focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#2563EB] dark:text-blue-400 dark:hover:text-blue-300"
          href="/privacy"
        >
          Privacy policy
        </Link>
      </footer>
    </main>
  );
}
