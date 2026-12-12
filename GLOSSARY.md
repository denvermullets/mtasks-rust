# JAIT Desktop

The macOS desktop client for the JAIT issue tracker: an offline-first mirror of a user's teams that syncs with the JAIT Rails app.

## Language

### Finding things

**Command palette**:
The Cmd+K overlay for jumping to an issue, or to a view, team or project. It never filters a view.
_Avoid_: Global search, quick open, Cmd+K search

**View search**:
The Cmd+F text that narrows the current view's list in place.
_Avoid_: Header search, global search

**Hover card**:
The small panel that appears under an issue reference or mention in a body when the pointer rests on it, showing a summary of the thing referenced. It appears after a short delay and goes away shortly after the pointer leaves.
_Avoid_: Tooltip, popover, preview

### Views

**Saved view**:
A named snapshot of one team board's display options, filters and view search, owned by one user and shared with the web app. Opening it never changes the user's own board settings, and it changes only when the user explicitly updates it.
_Avoid_: Filter preset, bookmark, view (alone)

**Modified view**:
An open Saved view whose display or filters the user has changed but not yet written back. It can be updated or reverted.
_Avoid_: Dirty view, unsaved view

**Tab**:
An open place in the main area, with its own Terminals and a current page: a team's page, a project, or a cross-team page such as My Issues, Inbox or a Dashboard. All navigation happens in the active tab, to another team included; a new tab opens only when the user asks for one, and several tabs can be on the same page. At least one tab is always open (ADR 0004).
_Avoid_: Workspace, window, session

**Layout**:
A named arrangement of Panes that fills a whole tab, saying what each Pane shows and, for a Terminal, how to start one. Each tab uses one Layout; colors, fonts and keys are the same in every tab. A Layout never names a running Terminal.
_Avoid_: Workspace, arrangement, preset

**Config folder**:
The folder of plain files that customize the app on a device: its settings, keys, Layouts and themes. A person or an agent edits them, and they can live in a dotfiles repo and be copied to another Mac. The app never changes them on its own, and they never hold sign-in details or what the app remembers between launches (window size, collapsed sections, board filters).
_Avoid_: Settings folder, preferences, config (alone)

**Home page**:
The one team board, Saved view or dashboard the user lands on at first launch, shared with the web app. A relaunch reopens the Tab that was active instead; a Tab whose team or dashboard is gone goes to the Home page.
_Avoid_: Default view, start page

### Dashboards

**Dashboard**:
A user-owned, cross-team page made of Dashboard groups, shared with the web app. It can be the user's Home page.
_Avoid_: Board (a single team's Lane columns), view (see Saved view)

**Dashboard group**:
A named, colored section of a Dashboard with its own Sources and a position among the Dashboard's groups.
_Avoid_: Widget, panel, section

**Source**:
A team, project or label that a Dashboard group pulls issues from. A team or project Source is either "all issues" or "assigned to me". Label Sources narrow the group's issues; if the group has only label Sources, it pulls in every issue on those labels' teams.
_Avoid_: Filter, feed, query

### Staying current

**Notification**:
A per-user record that someone acted on an issue the user cares about (a mention, a comment, an assignment). It is either unread or read; once read it never becomes unread again.
_Avoid_: Alert, activity (activity is an issue's history, not a user's feed)

**Inbox**:
The cross-team view listing the user's Notifications, newest first.
_Avoid_: Notification center, feed

**Notification poll**:
The frequent, cheap check for new or changed Notifications and the unread count.

**Data sync**:
The slower cycle that pushes queued local edits and pulls changed team data (issues, projects, labels, members).
_Avoid_: Sync lane (a Lane is a board column)

### Issue relationships

**Sub-issue**:
An issue that has a parent issue. It has exactly one parent, in the same team, and sub-issues can nest to any depth. An issue can never be its own ancestor, so the parent links have no loops. A parent issue is the issue a Sub-issue hangs under.
_Avoid_: Child task, subtask, nested issue

**Hierarchy**:
The tree of Sub-issues, read from the top-level issue (one with no parent) down through every level.
_Avoid_: Breakdown, tree view (the Hierarchy is the data; the outline is how it is shown)

**Dependency map**:
One issue's view of what blocks it and what it blocks, followed chain by chain up and down to a chosen depth, plus the issues it relates to or duplicates. Its other tab shows the issue's Hierarchy.
_Avoid_: Dependency graph, blocker tree

**Project dependency map**:
A project's issues laid out left to right, ranked by blockers: an issue sits to the right of everything that blocks it.
_Avoid_: Gantt, project graph, roadmap (a team page of projects by date)

### History

**Activity**:
An issue's timeline of field changes, dependency changes, comments and incoming references, as the server recorded them.
_Avoid_: Event log, history

**Pending change**:
A desktop edit shown in an issue's Activity before the server has recorded it.
_Avoid_: Local event

### Files

**Attachment**:
A file listed on an issue, comment or project, separate from its text. It can be deleted on its own.
_Avoid_: File (too vague), upload

**Inline image**:
An image embedded in the text of a description or comment, appearing where it was pasted. It is not an Attachment and is not listed with them; it goes away only by removing it from the text.
_Avoid_: Attachment, embedded file

**Pending upload**:
An Attachment or Inline image the user has added on the desktop that has not reached the server yet. It shows as pending until it lands, or as failed if the server refuses it.
_Avoid_: Draft attachment, queued file

### Scheduling

**Recurring issue**:
A schedule template, owned by a team, from which the server creates a new issue on each run (daily, weekly or monthly). It is not itself an issue and never appears on a board; the issues it creates keep a "From recurring issue" link back to it, and survive its deletion.
_Avoid_: Recurring task, scheduled issue, issue template

**Next run**:
The date, in the Recurring issue's time zone, on which the server will next create an issue from it. The server calculates it, so the desktop shows "pending" instead of a date until a new schedule or start date has synced.
_Avoid_: Due date (an issue's deadline), next occurrence

**Starts on**:
The date the user picks for a Recurring issue's first run, or the date to resume from when rescheduling. It is sent only with a schedule change, and defaults to today; editing it counts as a schedule change even when it is set back to today.
_Avoid_: Start date (a project's date), first run

**Paused**:
The state of a Recurring issue that creates no issues until it is resumed. Pausing keeps the schedule; the opposite state is Active.
_Avoid_: Disabled, inactive, stopped

### Appearance

**Theme**:
One of the desktop's named sets of colors, shared by the phone under the same name and key (every desktop theme, Nervosa included). Each is either light or dark. The Terminal's colors always come from the current Theme.
_Avoid_: Color scheme, skin, Terminal theme (there's no separate one)

**Theme mode**:
The phone's System, Light or Dark setting. It picks which of the two Theme slots is in use; System follows Android's dark mode.
_Avoid_: Theme (that's the named colors), dark mode (that's Android's)

**Light theme / Dark theme**:
The phone's two Theme slots: the light Theme to use in light mode and the dark Theme to use in dark mode. Each slot only holds Themes of its own kind. They're chosen on the phone and never synced.
_Avoid_: Day/night theme, primary theme

**UI font**:
The typeface for all of the phone's text outside a Terminal, chosen from the desktop's fonts under the same names and keys. It's chosen on the phone and never synced.
_Avoid_: App font, system font (System is one of the choices: Android's own)

**Terminal font**:
The monospace typeface a phone Terminal draws in, chosen from the desktop's monospace fonts, together with its size. It's separate from the UI font, chosen on the phone and never synced. Pinching on any Terminal changes the size.
_Avoid_: Mono font, code font

### Terminals

**Terminal**:
An interactive shell session that runs on a Host. Its contents never reach the server: only that it exists and its state (Needs you, Working, Idle) may. It belongs to the tab it was started in and stays with that tab wherever the tab goes, until it is moved to another tab or closed (ADR 0004).
_Avoid_: Console, shell, agent session

**Host**:
The Mac whose Terminals run on it. Once the user allows it, its Terminals keep running in the background while the desktop app is closed; otherwise they stop when the app quits. Other devices reach its Terminals only by connecting to it directly, never through the server. The server knows only whether the Host is there, asleep or offline, and the state of each of its Terminals, so a device that can't reach the Host still sees that much.
_Avoid_: Server (that's the JAIT Rails app), daemon, machine

**Paired device**:
A device, such as a phone, that the Host's owner approved to reach that Host's Terminals directly. It stays paired until it is removed on the Mac, it unpairs or signs out of the server, or the Mac changes Tailscale account; pairing it again replaces the old pairing. The desktop app on the same Mac is never a Paired device: it doesn't need to pair.
_Avoid_: Client (that includes the desktop app), linked device, trusted device

**Pairing**:
Approving a device on the Mac so it becomes a Paired device. It is started only from the desktop app, and only devices signed in to the owner's own tailnet account can pair. It never signs the device in to the server: a device must already be signed in there before it can pair (ADR 0014).
_Avoid_: Linking, login, sign-in (signing in to the server is separate)

**Input holder**:
The one device whose typing goes to a Terminal and whose size it's drawn at. Typing, pasting or clicking into a Terminal makes that device its Input holder. When the Input holder stops showing it, the next device to look at it takes over without typing. Other devices showing it see who holds it, such as "On iPhone".
_Avoid_: Owner, controller, active device

**Open**:
The state of a Terminal whose shell is still alive, even if it's sitting at a prompt. A tab counts its open Terminals.
_Avoid_: Running, active

**Busy**:
The state of an open Terminal with a program other than the shell in the foreground. Closing a busy Terminal asks first. Quitting the app asks only when its Terminals would stop with it, which is when the user hasn't allowed Terminals to run in the background; otherwise they keep running on the Host.
_Avoid_: Running, active

**Working**:
The state of an Open Terminal that doesn't Need you and whose program is doing something right now: the program says so, or it is visibly using the computer. A Terminal stays Working through brief pauses.
_Avoid_: Busy (that only means a program is in the foreground), active, running

**Idle**:
The state of an Open Terminal that is neither Needs you nor Working: sitting at a prompt, or running a program that's waiting quietly. A Busy Terminal can be Idle, like a dev server with no traffic.
_Avoid_: Stopped, inactive, Busy

**Stopped**:
The state of a Terminal that isn't Open: its shell has exited, or it was restored on launch and hasn't started yet. It stays in its tab and keeps its name and working directory. A Terminal restored after the Host restarts starts when a client first attaches to it by showing it in a pane; one that ended by itself (its shell exited, or the Host crashed) waits for Restart, which starts a new shell in it.
_Avoid_: Closed (closing removes the Terminal), Dead (a Rust-side failure of the Terminal itself), Not started (only one way to be stopped)

**Terminal panel**:
The area of a tab that holds its Terminals, beside the page. It sits on one Dock, and the page takes the rest of the window.
_Avoid_: Console, drawer, terminal window

**Dock**:
The edge the Terminal panel sits on: bottom, left or right. It's an edge of the tab's area, so the sidebar stays between a side Dock and the window edge when they share a side. It's the same for every tab on this device.
_Avoid_: Position, side, placement

**Pane**:
One slot of a tab's Layout, showing one thing: a board, issue, inbox, dashboard, Terminal, or a Claude view of a Claude session. Panes split the tab between them and can be rearranged; how they're arranged belongs to the tab.
_Avoid_: Split (that's the act of dividing), window, tile

**Needs you**:
The state of an Open Terminal whose program is waiting on the person: it is blocked on a prompt, failed, finished with a result to read, or asked for a notification. It lasts until the person looks at the Terminal on any device or the program says it moved on. A bare bell doesn't count.
_Avoid_: Alert, attention, unread

**Terminals section**:
The part at the bottom of the sidebar listing every Open Terminal in every open tab, in tab order then strip order. Rows never move when a Terminal changes state; a dot on each shows whether it Needs you, is Working or is Idle. Picking one goes to its tab and shows it there; it never moves the Terminal.
_Avoid_: Agents, active terminals, terminal list

### Updates

**Release**:
One published version of the app, with its update download, its installer and its notes, available to anyone from the release host.
_Avoid_: Build (a build isn't published), version (a Release has a version)

**Release manifest**:
The single small public document that describes the latest Release and carries the Release notes of every Release. The app reads it to learn whether an Update exists.
_Avoid_: Feed (feed is avoided for Notifications), appcast

**Release notes**:
The user-facing changes in one Release, as written in the changelog. The update notice shows the Release notes of every Release newer than the installed one.
_Avoid_: Changelog (that's the whole file), what's new

**Update**:
A Release newer than the one installed on this device.
_Avoid_: Upgrade, patch, new build

**Staged update**:
An Update that has been downloaded and verified and is waiting to be installed. It's installed at the next Clean quit, and it waits across launches until then. The update notice calls it "ready".
_Avoid_: Pending update (a Pending change is unsynced edits), downloaded update, queued update

**Clean quit**:
The app is asked to quit and finishes quitting, whether from Cmd+Q, the close button, the Dock, Restart now, or a logout, restart or shutdown. A force quit or a crash is not a Clean quit.
_Avoid_: Normal quit, graceful exit

### Claude

**Claude session**:
One Claude Code conversation on this device, whether it runs in one of the app's Terminals or somewhere else. Everything known about it stays on this device and never reaches the server.
_Avoid_: Agent session, Claude Terminal (a Terminal can run several Claude sessions over time), chat

**Subagent**:
A helper Claude that a Claude session starts to do one task. It belongs to that Claude session, has its own model and its own tokens, and ends when its task is done.
_Avoid_: Agent, worker, child session

**Usage**:
How much of the Claude account's plan allowances has been spent, and when each one resets. It belongs to the account, never to a single Claude session; a Claude session's numbers are its tokens and context.
_Avoid_: Limits, quota, session usage

**Claude panel**:
A tab's own view of a Claude session, beside its Terminal panel's Panes rather than among them: its Transcript, under a strip of gauges (Context, Cache, estimated cost) that each open their detail in place. It is open or closed, has a width, and is saved with the tab's arrangement. A following Claude panel shows whatever Claude session its tab's focused Terminal is running, and keeps showing the last one when that Terminal runs no Claude. A pinned one stays on one particular Claude session wherever it runs, in any tab or outside the app, and keeps showing it after it ends. A tab has exactly one. A Claude panel isn't a Pane or a Terminal: it doesn't count toward the four-Pane limit, and closing it never touches its Claude session.
_Avoid_: Claude pane (the old name, from when it was a Pane), agent pane, inspector

**Transcript**:
A Claude session's prompts and what Claude did for each, step by step, with its Subagents. Picking a Subagent shows that Subagent's own Transcript.
_Avoid_: Activity (that's an issue's timeline), log, history

**Session archive**:
A record, kept for good, of every Claude session this device has seen: its tokens over time, estimated cost and what it was about, plus the same for its Subagents. It includes sessions that ran while the app was closed, as long as Claude Code still had their record when the app next opened. It doesn't keep the Transcript: a session's Transcript can be shown only while Claude Code still keeps it on this device. It's shown in its own tab view, not in a Pane, and there's only ever one of it.
_Avoid_: History (avoided next to Activity), past sessions, session log
