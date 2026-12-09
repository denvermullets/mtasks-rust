# Phone dependency maps and Hierarchy are vertical outlines

> ADR numbers follow the desktop repo (mtasks-rusty), which keeps a copy of this record.

On the phone, an issue's **Dependency map** and **Hierarchy** keep desktop's structure: one page with a Dependencies | Hierarchy switch. Desktop draws a left-to-right graph canvas; the phone lays the same data out top to bottom as an outline. A **Project dependency map** gets the same treatment. Decided in JRAN-17, under the map JRAN-1 (Map: Android app). The prototype (variant B) is attached to that ticket.

- **Getting there**: ⋮ on the issue screen (ADR 0019) offers Sub-issues & Hierarchy and Dependency map. Both push the same page onto the Tab's back stack, open at the matching tab. When the issue has a parent, Sub-issues or any dependency, a **Relations row** sits under the body: chips for the parent, Sub-issue progress (done/total), "blocked by N" (open blockers only, in a warning colour), "blocks N" and the related/duplicate count. Each chip opens the matching tab. An issue with no relations shows no row, so ⋮ is how the first link gets added.
- **Dependencies tab**: a depth selector (1–5, default 3, as on desktop) above a vertical chain. The levels of issues that block this one sit above it, nearest last. Then comes the focus card, with chips under it for related issues and duplicates, each tagged with its kind. Below are the levels it blocks, nearest first. Each row carries a small "blocks X" or "after Y" line, standing in for the graph's arrows. A "More beyond depth N" note offers one more level when the chain goes deeper.
- **Hierarchy tab**: the whole tree the issue sits in, from its top-level issue, as an indented outline. Levels 3 and deeper start collapsed, except the path down to the focus issue. Each parent shows its done/total count, and the focus row is highlighted.
- **Moving around**: tapping a row recentres the page on that issue; the top bar and both tabs follow it. Tapping the focus card opens the issue. Recentring replaces the page rather than stacking a new one, so Back leaves the map in one step.
- **Long-press a row** for: Open here, Open in new Tab, Centre the map on it, Remove link (on the Dependencies tab), and, on the Hierarchy tab, Add sub-issue under it, Move under… and Detach.
- **＋** (a floating button) opens one link picker: chips for the kind (Blocked by, Blocks, Relates to, Duplicates, Sub-issue, Parent) over Jump's issue search. On the Hierarchy tab it starts on Sub-issue and also offers "New sub-issue…", which opens the new-issue form with the parent filled in. A link that would make a blocking loop, or make an issue its own ancestor, is refused on the spot. Every add and remove writes locally and queues for sync, like any edit.
- **Project dependency map**: reached from the project page (JRAN-18 decides where on it). It shows rank sections stacked top to bottom: Rank 1 ("start here") holds issues nothing in the project blocks, and each later rank sits after everything that blocks it. Every row after Rank 1 carries an "after X, Y" line. Desktop's Active / All switch is kept.

## Considered Options

- **Relations page** (variant A): one page per issue with a section per relation (parent path, Sub-issues, Blocked by, Blocks, Related, Duplicates). It showed direct links only, with ＋ on each section, and you walked a chain one page at a time. Rejected: there's no view of a whole chain, and it drops desktop's depth control.
- **Canvas** (variant C): desktop's graph as it is, on a canvas you drag and zoom, with the Hierarchy drawn as a tree diagram. Rejected: only about two and a half columns fit at depth 2, so reading a chain means panning back and forth. Cards are also too small to read without zooming in.
- **Relations row always shown**, with a "No relations · ＋" chip on bare issues. Rejected: it adds a line to every issue for no information. Keeping it to issues that have relations fits ADR 0019's minimal screen.
- **Leaving the Project dependency map to JRAN-18.** Rejected: it's the same outline as the issue map, so it's settled here. JRAN-18 only places its entry point.

## Consequences

- This departs from parity on purpose: the phone draws no dependency graph or connector lines. The data and the depth control are the same as desktop's.
- Rust already builds the graph levels (`dep_graph::issue_graph`, `project_graph`) and the outline rows (`hierarchy`) for desktop. These move into the shared core (ADR 0017) and are returned as screen-ready lists (ADR 0013); Kotlin draws rows and nothing else. The loop and ancestor checks for the link picker live in Rust too, so both apps refuse the same links.
- The Relations row needs a cheap per-issue summary (parent, Sub-issue done/total, open blocker count, blocks count, related count) from the same query that loads the issue.
- Which nodes the user expanded or collapsed in the Hierarchy is UI state of the Tab, kept with its back stack, never synced.
