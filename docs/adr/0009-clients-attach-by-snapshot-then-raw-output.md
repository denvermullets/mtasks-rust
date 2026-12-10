# Clients attach to a Terminal by snapshot, then follow its raw output

When a client attaches to a Terminal, the Host sends a libghostty binary snapshot of that Terminal's emulator. After that it sends the raw PTY output and every resize, in order and seq-numbered, in the envelope from JRST-761. Every client, the desktop app over its Unix socket and the phone over the tailnet, runs its own libghostty-vt emulator from that stream and draws from it. The Host never sends rendered cells. Decided in JRST-764, under the map JRST-757, from a prototype (`proto_jrst764_screen_transport.rs` and its results, attached to JRST-764).

## Considered Options

- **Rendered cell rows and diffs, which clients only draw.** About the same bytes as raw output for interactive programs (vim, top, Claude Code: within a few KB either way). Wins about 80× on an output flood (`seq 1 200000`: 7–22 KB instead of 1.5 MB). Rejected: the phone would get no local scrollback, selection or links without round trips, and the desktop would need a second drawing path. The catch-up snapshot below covers floods.
- **The Host sends cells to the phone and the raw stream to the desktop.** Rejected: two protocols to keep in step for one win the catch-up rule already gets.
- **Refusing to attach when snapshot versions differ.** Rejected: the Host upgrades itself ahead of the phone app (ADR 0008), so the phone would be locked out right after a Host upgrade.
- **Holding Host upgrades until paired clients support the new snapshot version.** Rejected: it couples the Host's release train to App Store review.

## Consequences

- **Resizes travel in the stream.** The input holder's resize is an event in the same seq'd stream as the output, so every emulator reflows at the same point. In the prototype, a client that attached at laptop width and then got the phone-width resize matched the Host on every event.
- **Screen first, history after.** The Host encodes the full snapshot, but the client draws as soon as the part before the snapshot's READY marker arrives (a few KB). Older history pages stream in behind it. With 10k lines of history, a snapshot is 80–180 KB.
- **Catch-up snapshot.** When a client's unsent backlog passes a cap (sized in the protocol ticket, around 256 KB or about a second of link), the Host drops that backlog and sends a fresh snapshot. A flood then costs roughly one snapshot per catch-up, not every byte. Resume after a reconnect works the same way: replay from `last_seq` if it's still buffered, otherwise send a snapshot.
- **Version mismatch degrades instead of failing.** The handshake carries the snapshot format version. If the client can't read the Host's version, the Host sends a VT re-emit (libghostty's `Formatter` in VT mode). The client shows a notice to update JAIT. A re-emit gets the active screen right, but it loses the inactive screen (after quitting vim the shell screen is blank) and soft-wraps (the next resize reflows differently).
- **History at the cap is best-effort.** Once scrollback reaches its limit, a client keeps a slightly different set of the oldest lines than the Host, because trimming is page-based. The screen and recent history always match.
- **The Mac parses output twice**, once in the Host and once in the desktop app. This is accepted. libghostty-vt parses fast, and the desktop keeps its existing drawing path, which reads a local render state.
- Host and clients must create Terminals with the same scrollback limits and with continuation tracking turned on, so a snapshot can be taken in the middle of an escape sequence.
