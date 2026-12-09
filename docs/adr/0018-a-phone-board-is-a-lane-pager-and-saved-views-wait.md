# A phone board is a lane pager, and Saved views wait

> ADR numbers follow the desktop repo (mtasks-rusty), which keeps a copy of this record.

A team board on the phone, and My Issues, is a **lane pager**. One group of issues fills the screen as a vertical list of cards. A strip of chips above it names each group with its count, and a sideways swipe or a chip tap moves to another group. This is the phone's only layout. There's no Board/List switch, no kanban columns and no stacked sections. Decided in JRAN-15, under the map JRAN-1 (Map: Android app). The prototype (variant A) is attached to that ticket.

- **Moving a card**: long-press opens a "Move to" sheet listing the current grouping's values (lanes, priorities, assignees or projects), plus "Open issue". A tap opens the issue in the active Tab. There's no drag or swipe-to-move.
- **Display & filter** is a full page pushed onto the Tab's back stack, reached from the chip row. It holds grouping (which decides the pages), ordering, show/hide completed issues, card properties and filters. View mode, sub-groups, empty groups/rows and the dependency overlay don't exist on the phone.
- **View search**: ⌕ in the top bar turns it into a search field that narrows the list in place. An active search or filter shows as a removable chip.
- **My Issues** uses the same screen. Cards carry their team key, and lanes from different teams merge by name, as on desktop.
- The phone keeps **its own display options** per team board and for My Issues, stored on the phone and never synced (desktop keeps its own in `Config` the same way). The group on screen is UI state of the Tab, kept with its back stack.

**Saved views wait for a later release.** They stay inside desktop parity, but the first release neither lists nor opens them: the drawer and Jump leave them out. When they arrive, a Modified view is updated or reverted from the ⋮ menu, with no banner, and opening one draws it as a lane pager whatever its view mode says.

## Considered Options

- **Stacked list**: every group as a collapsible section, swipe a card to the next lane. This is closest to desktop List mode, but a long board turns into a long scroll and lanes far down are hard to reach. Rejected.
- **Mini columns**: a zoomed-out kanban about two columns wide, with drag between columns and tap-to-zoom. Rejected: cards are too small to read, and dragging is fiddly on a phone.
- **Honouring the Board/List view mode on the phone.** Rejected: the phone has one layout, so the setting would have nothing to switch.
- **Display options in a bottom sheet** (variants A and C). Rejected in favour of a full page that Back closes.

## Consequences

- This departs from parity on purpose: desktop's Board mode, sub-groups and the dependency overlay have no phone equivalent.
- Rust's board query (ADR 0013) is the same grouped, filtered and sorted result as on desktop. Kotlin pages through its groups. The phone's display options need their own local storage in the Android range of the migration sequence (ADR 0017), or in Kotlin preferences.
- A Home page that is a Saved view can't open in the first release. The phone opens that view's team board with the phone's own settings instead (JRAN-18 designs the Home page).
- A move from the sheet writes locally and queues for sync, like any edit.
