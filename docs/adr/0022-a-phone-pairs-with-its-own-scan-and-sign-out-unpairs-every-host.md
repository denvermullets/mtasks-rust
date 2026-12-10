# A phone pairs with its own scan, and signing out unpairs every Host

> ADR numbers follow the desktop repo (mtasks-rusty), which keeps a copy of this record.

The Host side of Pairing already exists (ADR 0010, JRST-853–858): the Mac's **Pair a phone** QR, the Approve dialog, the Paired devices list and the `Unpair` call. This record settles the phone's side. Decided in JRAN-135, under the map JRAN-1 (Map: Android app).

- **Two scans, never merged.** Sign in a phone (ADR 0014) and Pair a phone stay separate QRs and separate scans. Signing in happens once, in the tracker release; Pairing happens later, once per Mac. Each scanner accepts only its own kind and names the other when shown the wrong one ("That's a Pair a phone code. Sign in first, then pair from Terminals"). The app registers no `jait://pair` deep link, so a system camera scan does nothing.
- **Where it starts**: the Terminals destination's empty state ("Pair a Mac") and Settings › Hosts › ＋. Both open the same scanner.
- **Before connecting**, in order: is the Tailscale app installed (if not, a link to get it); is a VPN up (if not, "Turn on Tailscale", which opens the Tailscale app); then connect with a 10 s timeout. On failure: "Can't reach <Mac>", with a checklist: the Mac is awake and JAIT is running, this phone is on the same Tailscale account, JAIT isn't excluded in Tailscale's app settings. A token that runs out meanwhile reads "Code expired: show a new one on your Mac and scan again".
- **Waiting**: on `Pending` the phone shows "Approve on your Mac" with the Mac's name and Cancel (which drops the connection). `Paired` stores the device secret and lands on that Host's group in the Terminals destination. `Refused` shows the reason with Scan again.
- **Several Macs**: a phone may pair with any number of Hosts. Pairing a Mac again replaces its entry on both sides.
- **The Mac's name** comes from a new `name=` field in the QR (the Mac's computer name). Older desktops fall back to the first label of the tailnet DNS name. The phone can't rename a Host; pairing again refreshes the name. The QR stays on the Mac, so Rails still never learns the name (ADR 0012).
- **Settings › Hosts** lists each Host with its name, status (Reachable / Asleep / Offline / Can't reach, where live state from the Host beats Rails) and when it last connected. A Host's page shows its tailnet name, when it paired, and **Unpair**: `Unpair` if the Host is reachable, then always delete the secret locally. If the Host was unreachable, the phone adds "Also remove this phone in JAIT › Settings › Paired devices on the Mac".
- **Settings › Terminal** holds font size. The font follows the app's monospace font setting. Any extra-keys customisation is JRAN-134's call. The **Live connection** toggle sits under **Notifications**; how it behaves is JRAN-137's call.
- **Signing out unpairs every Host**: `Unpair` to each reachable one, then every device secret is deleted. The sign-out warning names the Macs it will unpair. A **401** keeps the pairings, and Terminals keep working, since the Host needs no Rails.
- **No backups**: the app opts out of Android backup entirely, so a restored phone starts fresh (sign in, then pair). A Keystore key that becomes unreadable (for example, the screen lock was removed) means that Host is no longer paired, and the phone offers Pair again. The Mac's old row for the phone stays until it's removed there; its last-seen date shows which one is stale.
- **Refusals that end a pairing** (removed on the Mac, the Mac's Tailscale account changed, a secret from another node) delete the secret and offer Pair again. Other refusals (version, transient) leave the pairing alone.

## Considered Options

- **One QR that signs in and pairs** (the Pair a phone QR also carries a sign-in code). It saves one scan for a brand-new phone after the Terminal phase. Rejected: that case is rare, every Pair a phone sheet would mint a Rails code, and it ties Pairing back to Rails, which ADR 0014 had just separated.
- **One scanner that routes by what it reads.** Rejected: each flow knows what it's waiting for, and a router invites "why did scanning this sign me in?" surprises.
- **Keep pairings across sign-out.** Pairings are tailnet-bound, not Rails-bound, so they could survive. Rejected: "sign-out leaves nothing behind" (ADR 0014) is simpler to trust, and a different user signing in must never inherit Terminals.
- **The desktop refuses to show the QR until the Host is registered with Rails.** Rejected: Pairing must never depend on Rails (ADR 0010). The phone learns the Host id from the Host instead (below).
- **A name on the phone you can rename.** Rejected: more UI for no real need. The Mac's own name is enough.
- **Match refusals on their English text.** Rejected: it breaks the first time someone rewords a message.

## Consequences

- **Desktop**: the Pair a phone QR adds `name=<computer name>` and drops the unused `&code=` seam (`host_client/pair.rs`).
- **Host protocol** (additive): `HelloAnswer::Accepted` and `Paired` carry the Host's Rails `host_id` when it has one, so a phone paired before registration, or across a re-registration, links to Rails state. `HelloAnswer::Refused` gains a `code` mirroring `RefuseReason` (`unknown_secret`, `pairing_void`, `wrong_node`, …), and `reason` stays as display text.
- **Rails**: nothing new.
- **Android**: the manifest declares a `<queries>` entry for the Tailscale package (its id still to be confirmed on a device, JRAN-6) and `allowBackup=false`. The VPN check uses `ConnectivityManager`'s VPN transport, which can't see a per-app exclusion, so the exclusion appears only as a checklist item.
