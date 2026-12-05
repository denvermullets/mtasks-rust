---
status: accepted
supersedes: ADR 0003
---

# Terminals belong to a Tab, and navigation stays in the Tab

A Terminal belongs to the Tab it was started in, and every navigation (sidebar, Projects, Roadmap, an issue reference, a hotkey) happens in the active Tab, whatever team or project it leads to. A new Tab opens only when the user asks for one: Cmd+T, "Open in new Tab" from a right-click, or the command palette, where every result that opens a page opens it in a new Tab (jumping somewhere with Cmd+K is a request to go elsewhere without disturbing the current Tab and its Terminals). We changed this because users run long sessions (a Claude agent, a dev server) in a Terminal and then go elsewhere. Under ADR 0003 the strip followed the page, so moving from the Board to a project and on to an issue swapped Terminals twice, and going to another team or project opened or focused a different Tab. In both cases the session stayed behind (JRST-469). The person working is the thing that stays put, so the Terminal should stay with what they are looking at: the Tab.

A Tab is no longer identified by what it shows. It has its own id and a current page, and any number of Tabs can be on the same team, project or cross-team page. A Tab is not tied to a team: going to another team moves the Tab, and its Terminals come along.

## Considered Options

- **Keep ADR 0003, but have a team Tab show only the team's own strip.** This fixes the strip swapping inside one team, but sidebar navigation to another team or project still lands in a different Tab, which is the complaint in JRST-469.
- **Keep ADR 0003, but save panel layout per strip instead of per Tab.** Panes would come back as you left them, but the strip still swaps under you as you navigate.
- **Per-Tab Terminals, but each Tab pinned to one team.** This keeps the team's Open count meaningful, but going to another team would still open or focus a different Tab and leave the session behind.

ADR 0003 rejected per-Tab Terminals because a Tab is short-lived and a project lasts. In practice a session belongs to a stretch of work, not to a project. Closing a Tab keeps its Terminals' records, so reopening the Tab gets them back.

## Consequences

- **Project Tabs go away as a kind.** A Tab on a project is just a Tab whose current page is that project. "Open in new Tab" on a project opens an ordinary Tab there.
- **Cross-team pages get a panel.** My Issues, Inbox and Dashboards are pages a Tab can be on, so a Tab on one keeps its Terminals. The rule that a cross-team Tab has no panel goes away.
- **Closing a Tab closes its Terminals**, asking first if any is Busy. The records stay with the closed Tab, so Cmd+Shift+T reopens it with its Terminals Stopped, keeping their names and folders. A Tab dropped from the reopen history takes its records with it.
- **A Terminal can move between Tabs.** The panel header lists the other Tabs' Terminals, and picking one moves it, running shell included, into the active Tab. That is how a session follows you into a Tab opened later.
- **Starting folder and default name come from where the Tab is when the Terminal starts**: the project's folder if it's on a project with one, else the team's, and the team's identifier for the name. A Terminal keeps both when the Tab moves on.
- **The sidebar no longer counts Open Terminals per team**, since a Tab's Terminals can come from several teams. The count moves to the tab bar, per Tab.
- **Removing a team** sends any Tab on it to the Home page. That Tab's Terminals stay with it.
- **Migration**: each stored Terminal goes to the open Tab for its project, else the one for its team, else a new Tab opened on its project or team. `terminal_records` gets a Tab id, and `open_tabs` gets stable ids in place of keys.
- **Terminal rows in the command palette, like Tab rows, go to the Terminal's existing Tab.** They open no page, so the new-Tab rule doesn't apply, and "Open in new Tab" on one acts as a plain pick.
- ADR 0001 still holds (parked state, reload on switch), but parked state is looked up by Tab id, not by `TabKey`.
