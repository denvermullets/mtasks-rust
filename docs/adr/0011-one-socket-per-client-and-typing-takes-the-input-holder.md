# Each client speaks to the Host over one socket, and typing takes the Input holder

Every client, the desktop app over its Unix socket and a Paired device over the tailnet, opens one WebSocket to the Host. Control calls and events are JSON text frames with request ids. Terminal streams are binary frames in the JRST-761 envelope, tagged with the Terminal id. Seq numbers count each Terminal's output and are the same for every client. Any key, paste or mouse report makes that client the Input holder and resizes the PTY to it. Decided in JRST-766, under the map JRST-757.

## Considered Options

- **A control socket plus one WebSocket per attached Terminal (Rex's shape).** Rejected: the phone would reconnect and authenticate once per Terminal, and a "Terminal closed" event could race that Terminal's last bytes. One slow Terminal delaying others on the shared socket is limited by the catch-up cap.
- **Seq per connection.** Rejected: the Host would keep a replay buffer per client. With seq per Terminal, one buffer serves every client, and `last_seq` means the same thing on any device.
- **An explicit "take over" button.** Rejected: "whoever typed last" needs no extra step on the phone. Focus alone takes the size only when nobody holds input, so a phone picked up after the laptop closed reflows at once, while looking never steals from a device that is still showing the Terminal.
- **A protocol version window only for the desktop app.** Rejected: the phone lags behind App Store review, so the Host serves its own major version and the one before it to every client (extending ADR 0008).

## Consequences

- **Attach is not focus.** Attach means "I'm showing this Terminal, stream it". It drives starting a Stopped Terminal and git. Focus means "I'm looking at it". Each client has at most one, and focus clears Needs you. The desktop attaches only the active Tab's Panes and re-attaches on a Tab switch through resume.
- **Every attached client reports its size** for each Terminal it shows, so the Host can resize at once when the Input holder changes. A client that isn't the Input holder draws at the holder's size (letterboxed or scaled) and doesn't reflow.
- **The roster is always pushed**: the full roster on connect, then deltas and `notify` events with a revision number. Clients never poll the Host, and a resume gets a fresh roster.
- **Sizes**: a 1 MiB replay ring per Open Terminal, a 256 KB unsent-backlog cap per client and Terminal (past it, the Host drops the backlog and sends a catch-up snapshot), and frames of at most 64 KB.
- **Calls split by client type**: Tabs (`set_tabs`), `foreground_pid`, pairing management and Stop all Terminals exist only on the local socket. A Paired device can close a Busy Terminal behind the same confirmation as the desktop.
- **Handshake**: `hello` carries the protocol major.minor, the snapshot formats the client reads, the client kind, the device secret (devices only) and, on resume, `{terminal_id: last_seq}` plus the roster revision. Minor versions only add things, and unknown message types are ignored.
