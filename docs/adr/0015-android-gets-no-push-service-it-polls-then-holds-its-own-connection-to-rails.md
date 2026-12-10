# Android gets no push service: it polls first, then holds its own connection to Rails

> Android-specific. The Android repo (mtasks-android) keeps a copy.

> Amended in JRAN-229: a refused Live connection stops the Live connection and leaves the session signed in. Only a 401 on sync or on a Notification poll signs the phone out.

Rails alone delivers the phone's System notifications. There's no Firebase/FCM, UnifiedPush or other relay. On Android, the only way to get a message to a sleeping phone without one of those is for the app to keep its **own** connection to Rails open. That takes a foreground service with a permanent notification and an exemption from battery optimization. Only the Terminal companion needs that cost: "A Terminal needs you" is useless an hour late. So delivery is **phased**:

- **Tracker release: polling only.** The app runs a Notification poll when it opens and from a periodic WorkManager job (15-minute floor, deferred in Doze, so realistically 15 minutes to an hour or more). It raises System notifications for what a poll finds. There's no foreground service and no Rails push work.
- **With the Terminal companion: the Live connection.** An optional, always-on connection from the app to Rails, held by a foreground service. Rails sends id-only events down it, and System notifications arrive within seconds.

iOS (later) keeps APNs as ADR 0012 has it. APNs is Apple's own platform service, and iOS doesn't allow a background socket. This amends ADR 0012 for Android, whose push path was APNs-only. Decided in JRAN-12, under the map JRAN-1 (Map: Android app).

## How the phone notifies (both phases)

- Every Notification Rails creates raises a System notification. So does every update to a "N issues were created" rollup, which replaces the earlier one by tag rather than stacking. Rails holds no per-user push preferences. Muting is done with Android's per-channel settings.
- There are two channels, created up front: `inbox` (default importance) and `needs_you` (high). Needs you is grouped per Host and tagged per Terminal.
- The app builds each System notification from local data after fetching. If the fetch fails, it says "New activity in Inbox". Issue titles and comment text never ride in a push payload.
- When a Notification is read elsewhere, or a Terminal leaves Needs you, the phone clears its System notification. With polling this happens at the next poll; with the Live connection, Rails sends an event.
- There's no suppression while the user is at the desktop app. Reading there clears the phone.
- Phones with or without Google Play services behave the same.

## The Live connection (with the Terminal companion)

- The app authenticates with the phone's one user token (ADR 0014) and subscribes to one per-user stream. It carries ids only: Notification created or updated, Notification read, Needs you, and Needs you cleared.
- The phone gets Needs you for **all** of the user's Hosts and filters locally. `host_ids` in `push_device` exists for iOS only.
- On every (re)connect the app runs a Notification poll and `GET /api/v1/hosts`. It raises anything it missed: unread Notifications newer than the last one it raised, and Terminals that Need you now. A dropped connection delays alerts but never loses them.
- When the phone is also attached to the Host, a Needs you from the Host and the same Needs you from Rails share a tag (`host_id` + `terminal_id`), so the second replaces the first. If the user is looking at that Terminal, the app raises nothing.
- Rails applies its 60 s per-Terminal cap (ADR 0012) to these events too.
- It's a setting, on by default when the user grants notification permission during onboarding. With it off, the phone falls back to polling.
- **A refused Live connection is not a sign-out (JRAN-229).** When Rails refuses the socket (a 401 or 403 at the handshake, or ActionCable's `unauthorized` disconnect), the Live connection stops and doesn't retry, the foreground service ends, and the phone falls back to polling. The session stays signed in. The next app launch, sign-in or change to the setting tries again. A refusal can come from a server that lacks bearer-token auth on ActionCable or rejects the phone's Origin while REST accepts the same token. If a refusal signed the phone out, every sign-in on such a server would end at "Your session expired" within a second. A token that is really revoked still signs the phone out, through the next sync or poll 401.

## Considered Options

- **FCM HTTP v1 from Rails.** It works for a sideloaded APK and costs the phone nothing. Rejected: a Google project and service account in the path, which is what ADR 0012 already turned down. It also does nothing for phones without Play services.
- **UnifiedPush with a self-hosted ntfy.** No Google, but a second server to run, a distributor app on the phone, and Web Push encryption in Rails. Rejected.
- **Long polling instead of a socket.** It needs the same foreground service and battery exemption on Android, so it simplifies nothing there. Each waiting phone ties up a Puma thread, and the radio wakes on every reconnect. Rejected.
- **The Live connection from the first APK.** Rejected for now: a permanent notification and a battery cost before anything needs alerts within seconds.
- **Polling forever.** Rejected: Needs you has to arrive within seconds.

## Consequences

- **No Rails push work for the tracker release.** `PUT /api/v1/push_device`, its `apns_token` column and `HostNeedsYouPushJob` stay APNs-only, for iOS.
- Rails work for the Terminal companion phase (team 4, "needs rails work"):
  - A token-authenticated per-user stream.
  - Broadcasts from `NotificationService` (create and rollup), from mark-read and mark-all-read, and from the Host state report (Needs you through `notify`, and cleared when a Terminal leaves Needs you).
- **Still open, to be decided by measuring on a real phone before the Live connection is built:**
  - The protocol and keepalive interval. ActionCable is already running, but its server ping is a fixed 3 s; ntfy uses 45 s to save battery.
  - The foreground service type. `remoteMessaging` and `specialUse` have no time limit and may start at boot on Android 15.
  - Whether a foreground service keeps network access in Doze. The docs conflict, so assume the battery-optimization exemption is needed; a sideloaded app may ask for it.
  - Reconnect backoff with a WorkManager watchdog.
  - Settings guidance for Samsung, Xiaomi and OnePlus, whose own battery savers kill background apps.
- ADR 0013's platform glue loses FCM and gains notifications and, later, the foreground service.
