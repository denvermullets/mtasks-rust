# A phone asks the desktop app for a new Tab

> ADR numbers follow the desktop repo (mtasks-rusty), which keeps a copy of this record. Amends ADR 0023.

ADR 0023 let a phone start Terminals only in Tabs already open on the desktop. In practice that meant a project with no open Tab couldn't get a Terminal from the phone at all. Only the desktop makes Tabs (ADR 0007), and that stays true. What changes is that a device may now **ask** the desktop app to open one.

- **The ask**: `open_tab { team_key, project_remote_id? }`, from any client. It uses shared ids, the team's key and the project's web id, because local ids differ per device.
- **The relay**: the Host forwards it to the desktop app as `Event::OpenTab { request_id, ... }`, which devices never receive. The desktop opens a Tab on the team's Board, or on the project's page, the same way "Open in new Tab" does. It sends `set_tabs`, then answers `tab_opened { request_id, tab_id | error }`, a local-only call. The Host answers the device with `OpenTabResult { tab_id }`. Since the Tab is already stored by then, `create` into it works at once, and the Terminal starts in the Tab's folder (the project's, else the team's).
- **No desktop app**: `Refused` at once ("Open JAIT on this Mac to start a new Tab"). The Host doesn't invent the Tab. If the desktop is connected but silent for 10 s, the ask is refused too.
- **Phone**: the ＋ picker gains "New Tab for a team or project…". It lists the phone's non-archived teams and their synced projects that aren't completed or cancelled. A tap opens the Tab and starts a Terminal in it named after the team key. With no desktop Tab on any connected Mac, ＋ goes straight there.
- **Protocol**: minor version 2 (additive). An older Host answers `open_tab` as an unknown call. The phone reports that as "Update JAIT on this Mac".

## Considered Options

- **The Host makes the Tab and the desktop adopts it later.** This works with the desktop app closed. It's still rejected, as in ADR 0023: the desktop would have to accept Tabs it didn't make, and the folder settings live in the desktop app.
- **Start in an existing Tab but in another project's folder.** Rejected: the phone doesn't know the desktop's folders, and the Terminal would sit under the wrong project.

## Consequences

- The desktop's active Tab moves to the new one, as with any "Open in new Tab".
- While the Host waits for the desktop, the asking device's connection waits too, since handlers run inline per connection. That's at most 10 s, and normally well under one.
