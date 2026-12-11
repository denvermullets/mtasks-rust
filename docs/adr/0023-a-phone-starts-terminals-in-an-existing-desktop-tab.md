# A phone starts Terminals in an existing desktop Tab

> ADR numbers follow the desktop repo (mtasks-rusty), which keeps a copy of this record.

> Amended by ADR 0026: a phone may also ask the desktop app for a new Tab, so a project with no open Tab can get a Terminal.

A Terminal always belongs to a desktop Tab (ADR 0004), and phone Tabs own no Terminals (ADR 0016). ADR 0007 already lets a Paired device start a Terminal in an existing desktop Tab, with Tabs created only on the desktop. This record settles how the phone does that, and what it may do to a Terminal afterwards. Decided in JRAN-136, under the map JRAN-1 (Map: Android app).

Most of the protocol already exists in `jait-host`. The desktop mirrors its Tab list to the Host with `set_tabs` (local only). The Host stores the list, so it outlives the desktop app, pushes changes as `Event::Tabs`, and serves `list_tabs` to any client. A device may call `create` (into a Tab), `rename` and `close`. Each roster entry carries `tab_id`, name, state, busy, `input_holder`, `need`, `position` and `sidebar` (program, branch).

- **Where it lands**: every Tab group in the Terminals destination has a ＋ that starts a Terminal in that Tab. The top-level ＋ opens a Tab picker with the last Tab used on this phone preselected. The list is the Host's last-known one, so this works while the desktop app is closed.
- **No Tabs yet** (the desktop has never sent a list): ＋ is disabled and the Host's group reads "Open JAIT on this Mac to start a Terminal". The Host never invents a Tab.
- **Terminals of closed desktop Tabs** (a `tab_id` not in the Tab list: stopped records kept for Cmd+Shift+T) are hidden, as on the desktop. They come back if the Tab is reopened.
- **Name and folder**: the phone names the Terminal after the Tab's team identifier, from its own tracker data, as the desktop does. It sends no `cwd`; the Host starts it in the Tab's `cwd` (below).
- **Rename and Close** are offered on the phone. Close on a Busy Terminal shows the same confirmation as the desktop (`NeedsConfirm`). Stop, reorder and move to another Tab stay on the Mac (local-only calls).
- **A row** in the Terminals destination mirrors the desktop's Terminals section: name, state dot (Needs you / Working / Idle / Stopped), program and branch from `sidebar`, and who holds input ("On Mac") when another device is the Input holder.

## Considered Options

- **Always the desktop's active Tab.** Rejected: the Host doesn't know which Tab is active, and with the app closed there is none.
- **A dedicated "Phone" Tab the Host creates.** Rejected: it breaks "only the desktop creates Tabs" (ADR 0007), and the desktop would have to accept Tabs it didn't make.
- **Start in `$HOME`, or ask the phone for a folder.** Rejected: a phone-started Terminal should start where a desktop one would, and the phone can't know the desktop's folder settings.

## Consequences

- **Host protocol** (minor version, additive): `TabInfo` gains an optional `cwd`, the folder a new Terminal in that Tab starts in. The Host stores it with the Tab and uses it when `create` carries no `cwd`. Older desktops send none, so the Terminal starts in the Host's default folder.
- **Desktop**: `set_tabs` fills `cwd` from the Tab's current page (the project's folder, else the team's), and resends the list when either folder setting changes. It already shows Terminals another client creates (`host_client/terminals.rs`).
- **Rails**: nothing.
- **Android**: the Terminals destination groups by `tab_id` against the Host's Tab list, keeps the last-used Tab per Host locally, and handles `Event::Tabs` for Tab renames and closes.
