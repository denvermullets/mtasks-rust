# The phone keeps Tabs, with Terminals pinned beside them

> ADR numbers follow the desktop repo (mtasks-rusty), which keeps a copy of this record.

On desktop, Tabs matter: people keep several places open and move between them. So the Android app keeps them, rather than swapping them for a bottom nav of fixed destinations. Its main chrome is a **tab strip** at the bottom of the screen. Each **Tab** is a navigation window with its own back stack. Opening a team, project, issue, Dashboard or Saved view, from the drawer or from Jump, happens in the active Tab, as on desktop. The ☰ drawer holds what the desktop sidebar holds: Home page, My Issues, Inbox, Dashboards, then sidebar groups → teams → projects and Saved views. 🔍 in the top bar opens **Jump**, the phone's Command palette. Decided in JRAN-13, under the map JRAN-1 (Map: Android app). The prototype is attached to that ticket.

A phone Tab is **not** a desktop Tab. It's never synced to the desktop or the web, and it holds no Terminals. On desktop, a Terminal belongs to the Tab it was started in (ADR 0004). The phone never changes that; it only needs to reach the Terminals. About half the time, someone opens the app to check on a session. So **Terminals is a top-level destination**, pinned at the left of the tab strip, outside the Tabs, with a Needs you badge. It lists every Terminal on each Host, grouped by the desktop Tab that owns it. A Terminal opens **full-width**: no top bar and no tab strip, just a thin bar (back, name, desktop Tab, Input holder) and the extra-keys row.

## Back stack and deep links

- Back pops the current Tab's stack. At a Tab's root, Back closes the Tab, but never the last one. At the last Tab's root, it leaves the app.
- Back in Terminals pops to the Terminals list, then returns to the active Tab.
- A **Needs you** System notification lands in Terminals as [Terminals › that Terminal]. The user's Tabs are untouched.
- An **issue or project** System notification, or a link, opens a **new Tab** with a synthetic parent: [Inbox › issue] or [team › project]. Back from it returns to the parent, then closes that Tab.
- ＋ on the strip opens a new Tab on the Home page.
- Open Tabs and their back stacks are **restored locally** after the app is killed or the phone restarts, as a desktop relaunch reopens its Tabs.

## Considered Options

- **Bottom nav (Boards · My Issues · Inbox · Terminals) plus a drawer.** This is the Android default, but it drops Tabs, which matter on desktop. Rejected.
- **A drawer only, like the desktop sidebar, with one back stack.** No Tabs, and Terminals sit two taps deep. Rejected.
- **A hub root screen with a floating Jump pill and no chrome.** Back is always "up one", but there are no Tabs and every path starts at the hub. Rejected.
- **Plain Tabs with Terminals inside them (as on desktop).** Rejected: a Terminal's Tab belongs to the desktop, so phone Tabs can't own Terminals, and Terminals need to be one tap away.
- **Syncing open Tabs between phone and desktop.** Rejected: Tabs are navigation windows, and only Terminals are tied to a desktop Tab.

## Consequences

- Kotlin owns the Tabs, their back stacks and their local persistence (UI state, per ADR 0013). Rust needs a Terminals query grouped by Host, then by desktop Tab. The Host protocol must expose each Terminal's desktop Tab name.
- Every screen's design (board, issue, project, Dashboard, admin) sits inside a Tab under this chrome.
- Still open, with the Terminal companion UX: where a Terminal started from the phone goes, since it must belong to some desktop Tab.
- New Tabs from notifications can pile up. Revisit if that turns out to be a problem in use (for example, by reusing a Tab already on that issue).
