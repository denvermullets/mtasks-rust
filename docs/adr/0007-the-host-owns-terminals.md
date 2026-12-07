# The Host owns Terminals; the app is one of its clients

> Status: done. The cutover (JRST-839) removed the dev switch and the app's in-process PTY, sampler, attention and notify code. Every Terminal runs on the Host.

Terminals move out of the desktop app into a separate background process on the Host (the Mac), so they keep running while the app is closed and a phone can attach to them directly over the tailnet. That process owns everything about a Terminal except how it's drawn: the PTY and `libghostty-vt` emulator, every Terminal state (Open, Stopped, Busy, Needs you, Working, Idle), the decision to notify, key encoding, the Terminal records (name, Tab, working directory, order within the Tab) and git bar data. It keeps them in its own SQLite file, not `jait.db`. The desktop app is just one client. It keeps drawing, selection, links, Pane layout, Tabs and everything Claude, and it reaches Terminals over a local socket. We chose this so that every device sees one answer to "what is this Terminal doing", and the phone gets the same data as the desktop, with no logic copied between the two. Decided in JRST-762, under the map JRST-757.

This supersedes where ADR 0002 runs Terminals (owner threads inside the app). The `libghostty-vt` and Zig pins in ADR 0002 still stand.

## Considered Options

- **Keep Terminals in the app and have it serve the phone.** Rejected: the phone would lose its Terminals whenever the app quit, crashed or installed an Update.
- **The Host owns only the PTY and bytes, and each client works out state.** Rejected: Needs you and the push to the phone have to work with no client open. Two clients working it out separately would also disagree.
- **The Host shares the app's `jait.db`.** Rejected: an app Update doesn't upgrade a running Host (JRST-759). Two processes on different versions, both migrating one schema, is a trap. So the Host is the only writer of its own file, and the app keeps no copy.
- **Clients encode keys themselves.** Rejected: encoding depends on the emulator's modes, which live in the Host. Encoding in the Host means no client needs those modes, and a mode change can't race a key press.

## Consequences

- Screens and scrollback live only in the Host's memory. A Host restart (reboot, crash or upgrade) restores Terminals as Stopped with their name and working directory, and a restored Terminal starts when any client first shows it.
- Quitting the app only detaches, so it no longer asks about Busy Terminals. Stopping the Host is a separate act.
- Needs you clears when any client reports it is showing the Terminal. The Host decides when a notification is due, and each client delivers it. With the app closed, the Mac shows no banner.
- The desktop client sends the Host its Tab list (id + name), so the phone can start a Terminal in an existing Tab. Tabs are still created only on the desktop.
- The Host runs git only for Terminals some client is showing, so that background CPU and disk use stay low.
- The Claude watcher stays in the app and gets each Terminal's foreground pid from the Host. Claude on the phone is not decided yet.
- Each Host record also carries an opaque **start label** (the team and project the Terminal started on). The Host never interprets it. The desktop sets it, a Terminal the phone starts inherits its Tab's (the Tab list carries each Tab's team and project), and folder following is a Host `retarget(start, old_cwd, new_cwd)` call.

## Moving existing Terminals (JRST-768)

- The app hands its `terminal_records` to the Host in a one-time `import` call on first attach. The Host accepts it only while it holds no records, and it never reads `jait.db`.
- Record keys become Host Terminal ids unchanged, so `panel_states` Pane trees and the Claude panel need no remapping. `team_id` / `project_id` become the start label.
- The app leaves its old table untouched until the Host confirms the import, and drops it in a migration one release later. A downgrade in that window sees the records as they were at import. Terminals created later on the Host don't appear, and there is no reverse export.
- There's no in-app fallback. If the Host is down, the Terminal panel shows a Host-down state with Retry and keeps Pane layouts as they are. Unknown ids are dropped only once the Host has answered.
- The app's PTY, sampler, attention and notify code was removed in the release that ships the Host (JRST-839). The emulator stays for drawing (ADR 0009). The Claude watcher keeps its `SetTerminals` input, now fed with foreground pids from the Host.
