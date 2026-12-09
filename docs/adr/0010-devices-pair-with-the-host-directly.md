# Devices pair with the Host directly, with tailnet identity plus a device secret

A phone reaches a Host's Terminals only after Pairing, which happens between the Host and the phone without going through Rails. Only nodes signed in to the same Tailscale account as the Mac may pair. The Host reads that account from its own `tailscale status`, and it refuses tagged and shared-in nodes. On the Mac, **Pair a phone** shows a QR code holding the Host's tailnet address, its Host id and a one-time token that lasts 5 minutes and works for one device. The phone connects with it, the Mac shows that node's Tailscale name and login, and the owner clicks Approve. The Host then issues a random **device secret**. The phone keeps it in the Keychain, and the Host stores only its hash, together with the node's Tailscale StableID. Every later connection must present the secret **and** come from that StableID. Decided in JRST-765, under the map JRST-757. The Tailscale facts behind it are in JRST-758.

## Considered Options

- **Tailscale identity alone.** Simpler, but then any process on a paired node gets in, and nothing ties access to the app install. The secret is cheap, and binding it to the StableID makes a copied secret useless from another node.
- **A device keypair with challenge-response.** It protects against replay, but WireGuard already encrypts and authenticates the link. It adds key management for little gain.
- **Rex-style code matching on both screens.** The same-account check plus Approve on the Mac already cover the QR-shoulder-surfing case the code guards against.
- **Pairing or auth through Rails.** Rejected: Rails never sees Terminal traffic or names (ADR 0007), and the Host should work when Rails is down.
- **Handing the phone a Rails token at pairing.** Rejected: the Host would hold Rails credentials it can mint or share. The phone signs in to Rails separately and gets its own revocable token. (ADR 0012 later puts a one-time Rails code in the same QR. It's minted by the desktop app, not the Host, and the Host never sees it, so this still stands.)

## Consequences

- The Host keeps one row per Paired device in its own SQLite file: device id, display name, StableID, Tailscale login, secret hash, when it paired, when it was last seen. Pairing again from the same StableID replaces that row.
- Settings on the Mac lists Paired devices with Remove, and the phone has Unpair. Removing a device ends its live connections at once. Pairings don't expire. For a stolen phone, the user removes it on the Mac (or removes the node in Tailscale).
- If the Mac's Tailscale login changes, every pairing is void.
- Pairing is started only from the desktop app. No remote control call can start it.
- The desktop app never pairs: it trusts the owner-only Unix socket (0600) and checks the peer's uid.
- Pairing works when the user declined background running; the phone just sees the Host offline whenever the app is closed.
- The phone gets its own narrow Rails token by trading a one-time code carried in the same QR (ADR 0012). Superseded by ADR 0014: the phone signs in to Rails before pairing, and the Pairing QR carries no Rails code.
