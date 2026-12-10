# Can Iced render a whole-window split tree of mixed views cheaply?

Wayfinder ticket JRST-882 (map JRST-881). Desk research against the Iced source and our code; no prototype was built, so the redraw/CPU claims below are read from the code, not measured.

## Answer in brief

- **Version correction.** The ticket says Iced 0.13, but `Cargo.toml` pins `iced = "0.14"` (resolved `iced_widget 0.14.2`). Everything here is checked against 0.14.2; where 0.13.4 differs it is noted.
- **Iced can render it cheaply either way.** Neither option adds timers or wakeups on its own. The expensive part is not the widget but our **view state**, which assumes one live page (see "The real cost").
- **Recommendation: keep our own tree as the model (generalise `PaneTree`), do not adopt `pane_grid`.** Render it with a small custom widget, or with nested `row`/`column` using `FillPortion`. Use `pane_grid` only as a reference for the drag-drop-region UX.
- **Biggest blocker:** per-Pane view state. `App` holds a single `view`, `focused_lane`, `focused_issue`, `issues`, `lanes` and `scroll_state`, parked per Tab. Two live Panes need each Pane to own its own copy.
- **Second blocker:** a fixed-pixel sidebar cannot be expressed in `pane_grid`, because its splits are ratios only.

## 1. What `pane_grid` gives (0.14.2)

Source: `iced_widget-0.14.2/src/pane_grid.rs` and `pane_grid/*.rs` ([GitHub, 0.14 branch](https://github.com/iced-rs/iced/tree/0.14/widget/src/pane_grid)).

| Need | Verdict | Evidence |
|---|---|---|
| Vertical/horizontal splits, nested | Yes, but strictly **binary** with an `f32` ratio | `Node::Split { id, axis, ratio, a, b }` in `node.rs`. A row of 3 is two nested splits. ADR 0005's n-ary weights, same-axis merging and Dock-relative axes do not map onto it. |
| Resizing | Yes, divider drag via `.on_resize(leeway, f)`. `.min_size()` is **one global value** for every pane. | `pane_grid.rs` `update`: on press it hit-tests `split_regions`, on `CursorMoved` it publishes `ResizeEvent { split, ratio }` each move. |
| Fixed-pixel regions (sidebar width, panel height) | **No.** Ratios only, no max or fixed size. A window resize rescales every pane, whereas `window_arrangement.rs` keeps requested pixel sizes and clamps only when drawn. | `Node::pane_regions` / `Axis::split` take ratio and `min_size` only. |
| Drag to rearrange | Yes, but only by picking a Pane's **title bar** (`Content::title_bar` plus `TitleBar::always_show_controls`/pick area). Drop targets are only the grid's own panes and edges (`DragEvent::Dropped { target: Target::Edge \| Target::Pane(.., Region) }`). A drag from outside the grid cannot target it. | `content.rs` `is_over_pick_area`; `pane_grid.rs` ButtonReleased branch. ADR 0005 rejected it for this (JRST-570: chip drags). |
| Programmatic edits | Yes: `split`, `split_with`, `drop`, `move_to_edge`, `swap`, `resize`, `close`, `maximize`, `adjacent(pane, Direction)`. | `pane_grid/state.rs`. |
| Serialisation | No serde. `Pane` and `Split` are opaque `usize` ids (`Hash, Ord, Copy`). `State::layout() -> &Node` (public in 0.14, **absent in 0.13.4**) exposes the tree read-only; `Node` is `Debug + Clone` only. To restore, build a `Configuration<T>` (public enum) and call `State::with_configuration`. Ids are reassigned each load, so we would keep our own serialisable mirror anyway. | `state.rs`, `configuration.rs`, `node.rs`. |
| Focus | Only `on_click(Pane)` is published. Iced has no per-widget keyboard focus beyond text inputs and `operation::focusable`. "Active pane" is app state we would add. | `pane_grid.rs` `click_pane`. |
| Same view in two Panes | Fine at widget level: the view closure runs per pane and widget state lives in the per-pane `Tree`. | `PaneGrid::new` builds one `Content` per pane. |
| Maximise a pane | Yes (`maximize`/`restore`); other panes get a zero-size layout. | `layout()` in `pane_grid.rs`. |

### Redraw and wakeup cost of `pane_grid`

Read from `update` in `pane_grid.rs`:

- It is event-driven. No timers and no `RedrawRequest::NextFrame` while idle.
- It calls `shell.request_redraw()` only (a) on `CursorMoved` while a pane is picked (the drag ghost), and (b) when the cursor icon it would show differs from the last one it drew. Both are bounded to active interaction.
- Every event is forwarded to **every** pane body (`content.update` for all panes, minus the picked one), with no hit test. Each child must check the cursor itself, as any container does.
- Resizing publishes one `Message` per `CursorMoved`, so one app `update` plus a full `view()` per mouse move. That is the same cost as our current divider drag, which uses a `listen_with` subscription per move (`terminal/state.rs` `subscription`).
- `lazy` is already enabled in `Cargo.toml`, so heavy pane bodies can be wrapped to skip rebuilds. Iced still rebuilds the whole `view()` per message, so more live Panes means more `view` work per message.

## 2. What our own tree has today

- `src/terminal/pane_tree.rs` (2846 lines): pure, serialisable (`to_json`/`from_json`), n-ary weighted `PaneNode::Split { axis, children }`, up to 4 Panes, same-axis merging, pure geometry (`PaneTree::layout(size, dock) -> TreeLayout { panes: Vec<PaneRect>, dividers }`), pure `drag_divider`, `drop_on_edge`, `drop_on_centre`, `cycle_focus`, `split_focused`, `normalize`. It is heavily tested and has no Iced dependency.
- `PaneContent` is terminal-only (`terminal()`, `from_terminal`, `is_empty`). The content type is the only thing tied to terminals; the geometry and edit algebra are content-agnostic.
- `src/window_arrangement.rs`: pure rects for sidebar / Tab bar / page / Terminal panel / status bar, in pixels, with clamping order and sashes. This is hard-coded regions, not a tree.
- Rendering: `views/terminal_panel.rs::pane_body` draws one Pane (a `Canvas` per Terminal, inset in a rounded card). Chip drags, the divider grip and the ghost fade run off `listen_with` / `time::every(16ms)` subscriptions that exist **only while the drag or fade is active** (`terminal/state.rs` lines ~1613-1670). That already matches the "minimal wakeups" rule.

## 3. Option A: adopt `pane_grid`

Pros: resize, edge/centre drag-drop and hit-testing come free; fewer lines of widget code.

Cons:
1. Binary ratio-only tree breaks ADR 0005 (n-ary weights, merge rule, relative axes) and cannot hold a fixed-pixel sidebar or fixed-pixel Terminal panel height. Window resize would rescale the sidebar.
2. Drag needs a title bar on every Pane. That is extra chrome in every Pane and conflicts with the current borderless rounded cards. A Pane-header drag handle is also an affordance the user's herdr-style model may or may not want.
3. Drops from outside the grid (Terminal chips, sidebar items, new-Pane menu) are impossible, so our chip-drag code would have to stay and drive `State::drop` itself. That is two drag systems.
4. Not serialisable. We keep a mirror tree and convert both ways on every load and save, which is a second tree to keep in sync.
5. The four-Pane cap, `normalize` migrations, Dock-relative axes and the pure geometry tests would all be rewritten against opaque ids.
6. `min_size` is global; per-view minimums (a Board needs more width than an Inbox) cannot be expressed.

## 4. Option B: generalise our own tree (recommended)

1. Replace `PaneContent` with a `PaneView` enum: `Board`, `Issue(id)`, `Inbox`, `Dashboard(id)`, `Terminal(id)`, `ClaudePanel`, `Sidebar`, plus `Empty`. The tree, edits, JSON and tests carry over. Raise or drop `MAX_PANES` (the cap exists for narrow side panels; a whole window can take more, with a `min track` rule instead).
2. Make a Layout a `PaneTree` whose leaf set includes the Sidebar. Allow a **px-sized child** next to weighted children (a `Fixed(px)` track kind) so the sidebar and fixed panels keep pixel widths. `window_arrangement.rs` already holds the clamping rules to port. The Tab bar and status bar stay outside the tree.
3. Render by one of:
   - **Custom `Widget`** (~300-400 lines) that lays out child `Element`s at the pure `TreeLayout` rects and draws dividers. One layout pass, no nested containers, divider hit-testing in-widget. Same pattern as `Spinner` in `views/spinner.rs` and the existing canvases. Best for performance and for keeping geometry in one tested place.
   - **Nested `row`/`column`** with `FillPortion` (weights scaled to ints) and a divider element between children. No new widget, but dividers become separate `mouse_area`s and px tracks are `Fixed`. Less code, slightly more tree depth.
4. Drag-to-rearrange uses the existing chip-drag machinery (`drop_on_edge`, `drop_on_centre`, drop preview overlay, ghost), generalised from "chip" to "Pane header grip or sidebar item". Subscriptions run only during a drag.
5. Mid-drag redraw cost: a live divider drag costs one `update` plus a full `view()` per mouse move. To cut it, draw a preview line as an overlay during the drag and commit the new weights on release (a design option, untested). Our current live-resize behaviour is the baseline.

## 5. The real cost: views assume one fixed slot

Both options hit this. It is bigger than the widget choice.

- `App` has one `view: View` and one set of page state: `focused_lane`, `focused_issue`, `search_query`, `scroll_state`, `collapsed_sections`, `selected_team_id`, plus loaded data (`teams`, `lanes`, `issues`, ...). `grep -c 'self\.\(board\|issues\|lanes\|focused_lane\)' src/app.rs` finds about 198 uses in an 11,332-line file.
- `tab_state.rs::ParkedTab` swaps this whole bundle in and out when switching Tabs. A Layout with several live page Panes needs that bundle **per Pane**: a `PaneState { view, selected_team_id, focused_*, scroll, search, detail_from, comment_draft, ... }` with `ParkedTab` holding a `Vec` of them. This is the main refactor.
- `app.rs::view()` is a single `match self.view` that builds the main pane, wrapped by hand-built sidebar / Terminal panel / Claude panel regions (lines ~10090-10300). It becomes `render_tree(layout)` calling `render_pane(&PaneState)` per leaf. The existing arms (`View::Dashboard`, `View::Settings`, ...) mostly become `render_pane` bodies once they take `&PaneState` instead of `&self`.
- Data scope conflicts: `View::Dashboard`/`MyIssues` load cross-team mirrors and leave the selected team alone, while Board/Roadmap are team-scoped. Two Panes on different teams or scopes cannot share the single `self.issues`/`self.lanes`. Either the data layer becomes keyed by scope (shared cache plus per-Pane selection) or a Layout is limited to one team/scope per Tab at first. The shared-cache route is also the cheaper one for memory.
- Showing the same kind of view twice (Board + Board, Terminal + Terminal):
  - Widget state is fine (per-widget `Tree`).
  - Any fixed `scrollable::Id`/`text_input::Id` or `ScrollKey` would collide; ids must include the Pane id.
  - A Terminal's PTY has one grid size, so one Terminal in two Panes of different sizes shows one grid. Disallow duplicates for Terminals (a Pane picks a Terminal not already shown, as today) or mirror read-only. Claude panel duplicates would need the pinned-vs-following rule from GLOSSARY.md decided per Pane.
- Keyboard focus per Pane. Iced gives no per-widget keyboard focus; our keys come from one global `listen_with` and dispatch on `self.view` and the Terminal's `focused` flag (`keys.rs`, `terminal/state.rs::takes_keys`). A focused-Pane id replaces both: click or `cycle_focus` sets it, and the key handler dispatches on that Pane's `PaneView`. Text inputs keep working as now because a focused `text_input` captures the key event before our subscription sees it (`app.rs` ~4861).
- Terminal and Claude panels stop being special regions. The Dock concept, `window_arrangement::Dock`, relative axes (ADR 0005), `TerminalMessage::SetDock` and the Claude panel's open/width state would be superseded. That needs a new ADR; the glossary's Pane, Terminal panel and Dock entries change, and "Layout" is new.

## 6. Blockers and open questions

| # | Item | Severity |
|---|---|---|
| 1 | Per-Pane view state and data scope (section 5) | Large; the real work |
| 2 | Fixed-px sidebar in the tree needs a `Fixed` track kind; impossible in `pane_grid` | Decides A vs B |
| 3 | Terminal in two Panes: single PTY size | Decision needed (disallow or mirror) |
| 4 | Migration of stored Tab arrangements (`normalize`, ADR 0005 consequences, JRST-747 precedent) from region layout to a default Layout | Medium; JRST-747 is a template |
| 5 | Per-view minimum sizes and a tiny-window policy (today: "Too small" notice, fixed shrink order) | Medium |
| 6 | Whether a drag handle is a Pane header or something lighter | Design question, no Iced limit |

Nothing here is an Iced blocker. Both options render fine; the limits are our state model and the choice of tree shape.

## 7. Cost summary (read from code, not measured)

| | `pane_grid` | Own tree plus custom widget |
|---|---|---|
| Idle wakeups | none added | none added |
| During divider drag | one message plus full `view()` per move | same (or commit-on-release) |
| During Pane drag | `request_redraw` per move (picked pane) | existing drag subscription per move |
| Extra timers | none | none (fade tick only while a ghost fades, as now) |
| Layout work per frame | recomputes regions from the binary tree each `layout()` | one pure pass, cacheable per (tree, size) |
| New code | glue and a mirror tree | widget plus `Fixed` tracks, reusing about 2.8k lines of tested tree code |
| Per-Pane view state refactor | required | required |

Suggested follow-ups (not done here): a spike of the custom widget with two Boards and a Terminal to measure `view()` time, and a measured idle-wakeup check with `cargo run --features perf`.

## Sources

- Iced 0.14 `pane_grid`: `iced_widget-0.14.2/src/pane_grid.rs`, `pane_grid/{node,state,content,configuration,title_bar,axis}.rs` (https://github.com/iced-rs/iced/tree/0.14/widget/src/pane_grid, docs: https://docs.rs/iced_widget/0.14.2/iced_widget/pane_grid/). Read from the local cargo registry copy.
- 0.13.4 comparison: `iced_widget-0.13.4/src/pane_grid/`; the only API difference found in `State` is the missing public `layout()`.
- Our code: `src/terminal/pane_tree.rs`, `src/window_arrangement.rs`, `src/views/terminal_panel.rs`, `src/terminal/state.rs` (subscriptions), `src/app.rs` (`View`, `view()`, key subscription), `src/tab_state.rs`, `src/keys.rs`, `docs/adr/0005-*.md`, `GLOSSARY.md`.
