# Rails holds last-known Host state and sends Needs-you pushes, through narrow Host and device tokens

> Partly superseded by ADR 0014 (JRAN-11): a phone holds one full user token and no `device` token, and the Pairing QR no longer carries a Rails code. The Host's narrow `host` token stands.

> Amended: a notify is no longer dropped while the person is at the Mac. It is held for 60 s and sent if the Terminal still Needs you, so a Terminal nobody acknowledged always reaches the phone. The desktop registers the Host with Rails whenever it is signed in.

> Amended for Android by ADR 0015 (JRAN-12): Android gets no push service. It polls, and later holds its own Live connection to Rails. APNs and `push_device` stay, for iOS only.

Rails never sees Terminal traffic (ADR 0007), but a phone that can't reach its Host still needs to know whether the Host is there and whether anything Needs you, and it needs a push when that happens. So the Host reports a **full snapshot** of its state to Rails: Host id, protocol version, status, and for each Terminal only its id and state (Needs you / Working / Idle / Stopped). No names, no working directory, no Tab, not even the Mac's name. Rails replaces the Host's rows on every report. Pushes ride on the same report as an explicit `notify` list, because the Host already decides when to notify (ADR 0007). Rails just delivers through APNs. Decided in JRST-767, under the map JRST-757.

The Host and the phone each get their **own narrow Rails token**, never the user's full one. The desktop app registers the Host with the user's token, and Rails returns a `host`-scoped token bound to that one Host, which can only report its state. When the desktop app shows **Pair a phone**, it also gets a one-time code from Rails and puts it in the same QR. The phone trades it for a `device`-scoped token that can only read the user's Hosts and manage its own push registration. The Host never sees that code (ADR 0010).

## Considered Options

- **Rails infers pushes from moves into Needs you.** Rejected: it would copy the banner rule into Rails, and push even when the person is already looking.
- **Per-Terminal delta reports.** Cheaper on the wire, but they drift after a missed request. A snapshot is idempotent and heals itself, and a dozen Terminals is a few hundred bytes.
- **The Host uses the desktop app's user token.** Rejected: a background process would hold a token that can do anything the user can.
- **Only the desktop app talks to Rails.** Rejected: there would be no push while the app is closed, which is the main case.
- **The phone signs in with email and password, or a separate web QR.** Rejected: a second step, and passwords on the phone. Sharing the pairing scan keeps the credential separate but the gesture single.
- **Pushing to every device the user has and letting the phone filter.** Rejected: iOS can't hide a visible alert without an extension. Push registrations follow Hosts instead.
- **A hosted push relay (Firebase, OneSignal).** Rejected for now: a third party in the path and an account to run, for a single platform. APNs directly needs HTTP/2, so Rails adds `apnotic`.

## Consequences

- New Rails scopes `host` and `device` are **exclusive**: a token carrying one is refused everywhere except its own endpoints.
- Endpoints, all user-level (outside `/teams/:id`):
  - `POST /api/v1/hosts` (user token) registers or rotates a Host.
  - `PUT /api/v1/hosts/:id/state` (host token) is the report.
  - `DELETE /api/v1/hosts/:id` (user token) removes a Host and revokes its token.
  - `GET /api/v1/hosts` (device token, ETag) is what the phone reads.
  - `POST /api/v1/device_tokens/exchange` trades the QR code for a device token.
  - `PUT /api/v1/push_device` sets the phone's push token and the Hosts it follows.
- The Host reports on change, coalesced over 5 s (a move into Needs you skips the wait), and sends a heartbeat every 10 min. Best effort, it reports `asleep` on system sleep and `offline` on a clean exit. Rails treats a Host silent for 25 min as offline, worked out at read time.
- A notify goes out at once when the Mac has had no input in the last 2 min. Otherwise the Host holds it for 60 s, so the person can deal with the Terminal at the Mac. It's sent then if the Terminal still Needs you, and dropped if it left Needs you (acknowledged).
- The desktop app registers the Host (`POST /api/v1/hosts`, user token) whenever it is signed in and the Host holds no registration for that server, then hands the id and `host` token to the Host over the local socket (`set_rails`). Signing out clears it (`clear_rails`).
- The push text is fixed ("A Terminal needs you") and carries only `host_id` + `terminal_id`, collapsed per Host. Rails caps pushes at one per Terminal per 60 s and drops the rest.
- The phone polls `GET /api/v1/hosts` every 30 s only while it can't reach the Host and is in the foreground. The live roster from the Host always wins.
- A Host whose token was revoked (or whose Rails row is gone) gets 401 or 404 and forgets its registration. The desktop registers it again on its next connect.
- Rails work lands as a team 4 ticket ("needs rails work"), filed when the implementation projects are carved out.
