# A phone signs in with one full user token, from a desktop QR or a pasted token

ADR 0012 kept the user's full token off the phone because the phone was only a Terminal companion. The Android app is now a full tracker at desktop parity (ADR 0013), so it must read and write every team, and it ships before the Host. A second, narrow `device` token on the same phone adds no protection. So the phone holds **one user token**, read+write, on all teams, with no expiry, like the desktop app's. This partly supersedes ADR 0012 for phones; the Host's narrow `host` token stands. Decided in JRAN-11, under the map JRAN-1 (Map: Android app).

The main sign-in is a **"Sign in a phone" QR in the desktop app**. The desktop app asks Rails for a one-time code (the existing 5-minute, single-use exchange, extended to mint a full user token) and shows it with the Rails base URL. The phone scans it and trades the code for its token. The fallback, on the same screen, is **pasting a token** from the web `/api-tokens` page. It works with no Rails change, so the first APK can ship before the exchange is extended.

## Considered Options

- **Keep two tokens: a full one for the tracker and a `device` one for Hosts.** Rejected: both live on the same phone, so the narrow one protects nothing, and the phone would manage two sign-ins.
- **Email and password on the phone.** Rejected, as in ADR 0012: a new Rails endpoint and passwords on the phone.
- **A QR on the web `/api-tokens` page.** Works without the desktop app, but needs Rails UI work. Left for later if desktop-free sign-in is ever wanted.
- **Paste-only.** No Rails work at all, but poor UX as the main path.
- **Team-limited or expiring phone tokens.** Rejected: parity needs every team, and Rails has no refresh flow.

## Consequences

- Pairing no longer carries a Rails code: the phone is already signed in before it pairs. The `device` scope stays in Rails, unused by Android.
- Rails lets a user token through `GET /api/v1/hosts` and `PUT /api/v1/push_device` (today they demand the `device` scope exactly).
- Rails names each token minted by the exchange after the phone (for example "Android · Pixel 8"), so it can be found and revoked in `/api-tokens`.
- Rails adds `DELETE /api/v1/tokens/current` so a phone can revoke its own token.
- The token is stored Keystore-encrypted in no-backup storage. A phone restored from backup signs in again.
- **Sign-out** revokes the token on the server, deletes it on the phone, wipes the local SQLite copy, and drops queued edits after warning about any unsynced ones.
- **A 401** stops sync but keeps local data and queued edits, and asks the user to sign in again. Signing back in as the same user replays the queue; signing in as a different user wipes everything first.
- The Rails changes land as team 4 tickets ("needs rails work") when the implementation projects are carved out.
