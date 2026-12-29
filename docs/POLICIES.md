# Terms and store policies to settle before release

Checked against https://core.telegram.org/api/terms (December 2026). This is an
engineering reading, not legal advice.

| Item | State |
| --- | --- |
| 2.1 Own `api_id` | **To do:** register at https://my.telegram.org |
| 2.2 Say it uses the Telegram API, in onboarding and store listing | Done in app; repeat in listings |
| 2.3 / 2.4 Name and logo | "Cirro" — original layered cloud-vault mark, no Telegram logo |
| 1.3 Basic messaging features must work | **Open risk.** A storage-only client has no chat features. Existing apps of this kind ship anyway, which is not permission. Ask Telegram before a public release. |
| 3.3 Sponsored messages | The app only reads channels the user created for storage |
| 1.5 No AI training on platform data | None |

Telegram can restrict accounts or revoke an `api_id`. Users must keep another copy.

## Google Play (not yet submitted or reviewed)

- Target API 36. The app requests only internet, network state and biometrics.
- Scoped storage: no broad file access. Folder upload, backup and export are
  therefore disabled on Android until they use the Storage Access Framework.
- Background transfers need a foreground service (`dataSync`) with a Play
  declaration; not implemented.
- Data safety form, privacy policy URL and content/abuse policy for share links.
- A new personal developer account may require a closed test before release.

## Other platforms

- macOS: Developer ID signing and notarisation. Windows: code-signing certificate.
- Licences: libmpv (through `media_kit`) and PDFium have their own terms; check
  the exact binaries shipped (LGPL/GPL obligations) before distributing.
- This repository has no licence yet; the owner needs to choose one.
