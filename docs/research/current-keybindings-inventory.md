# Current keybindings inventory (JRST-884, map JRST-881)

Question: every keybinding today, the action (Message variant), the context, modifiers, sequences, conflicts, `GROUPS` drift, and what iced/macOS owns. Input to the user-editable keymap design.

Primary source is our code at `dfa87a4` (dev). Line numbers are for that commit. iced is **0.14** (`Cargo.toml:13`; `iced_widget 0.14.2` read from the cargo registry), not 0.13 as older notes say.

## 1. How a key press is routed

There is no single key table. A press goes through up to five separate mechanisms:

1. **Global listener** (`src/app.rs:4861-4877`): `event::listen_with` on `KeyPressed`. If a widget already `Captured` the event (focused text input/editor handled it), it is dropped, **except** Escape (always forwarded) and Cmd+Z / Cmd+Shift+Z (turned into `TextKey` undo/redo, `undo_input.rs:80`). Otherwise it becomes `Message::KeyPressed(key, mods)`.
2. **Terminal listener** (`src/terminal/state.rs:1683-1696`): when `takes_keys` is true (Terminal focused, panel visible, no modal: `terminal/panel.rs:562`) the global listener is **replaced** (`app.rs:4915-4920`), not supplemented. The terminal gets `TerminalMessage::Key(physical_key, mods, text)` and routes through `terminal/input.rs:48 route()`. This is a second, parallel key table that uses **physical** key codes.
3. **Widget-local key handling**: text_input / text_editor (iced defaults + our wrappers `undo_input.rs`, `undo_editor.rs`, `views/issue_detail.rs:1004 editor_binding`), dropdown and context-menu overlays (Esc only).
4. **Native menu bar** (`src/menu_bar.rs`): no menu item owns a key equivalent (every `key: None`; test `no_menu_currently_owns_a_shortcut`, `menu_bar.rs:~380`).
5. **AppKit/winit**: Cmd+Q, Cmd+M etc. (section 7).

`Message::KeyPressed` handler dispatch order (`app.rs:5360-5478`), first match wins and returns:

| # | Check | Source |
|---|---|---|
| 1 | Esc cancels Terminal panel move (grip), strip chip drag, strip rename, open hover card, open autocomplete list (each only when that state is active) | app.rs:5362-5392 |
| 2 | `form_key`: Tab / Shift+Tab, chip Enter/Space/Down/arrows/Esc, only when a form is open | app.rs:5394, app/form_keys.rs:150 |
| 3 | Tab in IssuePicker (dependency mode) cycles dependency kind | app.rs:5397-5405 |
| 4 | `handle_property_picker_key` when Modal::PropertyPicker | app.rs:5406, keys.rs:121 |
| 5 | Plain Enter accepts a confirm modal (Quit, Restart, TabClose, TerminalClose) | app.rs:5413-5418, 4848 |
| 6 | `handle_lightbox_key` when Modal::Lightbox | app.rs:5419, keys.rs:263 |
| 7 | `handle_inbox_key` (View::Inbox, no modal) | app.rs:5430, keys.rs:164 |
| 8 | Esc on DependencyMap / ProjectDependencyMap returns to the issue/project | app.rs:5436-5448 |
| 9 | `handle_issue_detail_key` / `handle_project_detail_key` (no modal), wrapped in `update_unless_focus_elsewhere` | app.rs:5449-5463 |
| 10 | `handle_dashboard_key`, then an inline Shift+C -> `ToggleFocusedSection` for dashboards (not in keys.rs) | app.rs:5464-5476 |
| 11 | `handle_key_press` (global + board + modal fallthrough) | app.rs:5477, keys.rs:6 |

So "context" is encoded by the order of `if` blocks in `app.rs` plus `matches!(self.view, ...)` checks, not by data.

## 2. Context vocabulary (as the code sees it)

- **Page** (`View`): `Board`, `MyIssues` (both = `on_board`, `app.rs:5424`; list mode `v` is the same context), `Dashboard(_)`, `Inbox`, `IssueDetail`, `ProjectDetail`, `DependencyMap`, `ProjectDependencyMap`, `ProjectList`, `Roadmap`, `RecurringIssues`, `Settings`, `Shortcuts`, `SessionArchive`. Pages with **no** page-specific keys: ProjectList, Roadmap, RecurringIssues, Settings (except form Tab order), Shortcuts, SessionArchive.
- **Modal** (`app.rs:824-880`): any open modal; special-cased: `CommandPalette`, `PropertyPicker`, `Lightbox`, `IssuePicker`, confirm modals (`QuitConfirm`, `RestartConfirm`, `TabCloseConfirm`, `TerminalCloseConfirm`), form modals (`IssueForm`, `ProjectForm`, `RecurringForm`, `NewDashboard`/`EditDashboard`, `NewGroup`/`EditGroup`).
- **Focus owner**: Terminal (`takes_keys`), Claude panel (`claude_has_focus`; only affects Cmd+W today, `app/tab_update.rs:108`), a text input/editor (captured), a form chip (`form_keys().focused`).
- **Sub-states**: `editing_description` (detail pages), open autocomplete list, open form dropdown menu, grip/chip drag, rename, hover card.

## 3. Global bindings (`handle_key_press`, keys.rs:6-117)

Active on any page when no modal is open and no text field/Terminal has the key. "Cmd" = `modifiers.command()` (Cmd on macOS).

| Keys | Message | Notes |
|---|---|---|
| Cmd+F (also Cmd+Shift+F) | `FocusSearch` | keys.rs:41. Arm is `"f"\|"F" if command`, **no shift test** |
| Cmd+K | `OpenCommandPalette` | keys.rs:42; lowercase `"k"` only |
| Cmd+P (no shift) | `GoToNextNeedsYouTerminal` | keys.rs:43 |
| Cmd+Shift+U | `OpenSessionArchive` | keys.rs:44 |
| Cmd+W | `Tab(CloseActive)` | keys.rs:45; lowercase only. Closes only the Claude panel if it has focus (tab_update.rs:108) |
| Cmd+T / Cmd+Shift+T | `Tab(New)` / `Tab(ReopenClosed)` | keys.rs:46-49 |
| Cmd+B | `ToggleSidebar` | keys.rs:50 |
| Cmd+Shift+L | `Terminal(ToggleClaudePanel)` | keys.rs:51 |
| Cmd+Shift+J | `Terminal(Hide)` | keys.rs:54 |
| Cmd+J | `Terminal(ToggleFocus)` | keys.rs:57; lowercase only |
| Shift+L | `OpenLabels` | keys.rs:60 (`shifted` = Shift and no Cmd/Ctrl/Alt) |
| Shift+I | `NavigateToView(Inbox)` | keys.rs:61 |
| Shift+P | `CreateProject` | keys.rs:62 |
| Shift+S | `SyncNow` | keys.rs:63 |
| `,` (plain) | `OpenSettings` | keys.rs:64 |
| `?` (shift or plain) and `/` (shift or plain) | `OpenShortcuts` | keys.rs:65. `/` plain is shadowed on detail pages (below) |
| Cmd+[ / Cmd+] | `Tab(Cycle(-1/1))` | keys.rs:68-69 |
| Cmd+Option+Left / Right | `Tab(Cycle(-1/1))` | keys.rs:101-106 (checked before bare arrows) |
| Cmd+1..9 | `Tab(Focus(n-1))` | keys.rs:73; digit parsed from the logical character |
| Esc | `CloseModal` | keys.rs:107 (also from modal branch, keys.rs:15); harmless with no modal |

Modal branch (`modal_open`, keys.rs:13-30): only Esc -> `CloseModal`; with the palette open also Down/Up -> `PaletteMove(+1/-1)` and Cmd+T (not Shift) -> `PaletteOpenInNewTab`. **Every other global shortcut is dead while any modal is open** (including Cmd+K, Cmd+W, Cmd+T, Cmd+1..9).

## 4. Page-specific bindings

All plain (no modifiers) unless noted. These are keys.rs functions called from app.rs.

**Board / My Issues / list mode** (`on_board`, keys.rs:79-112): focus lives in `focused_lane` / `focused_issue`.

| Keys | Message |
|---|---|
| Up/Down/Left/Right (modifiers ignored) | `FocusPrevIssue` / `FocusNextIssue` / `FocusPrevLane` / `FocusNextLane` |
| Enter, `e` | `EditFocusedIssue` |
| `c`, `n` | `CreateIssue` (no-op on cross-team Dashboard; MyIssues creates in latest team, app.rs:5303-5310) |
| `l` / `s` / `p` / `j` | `OpenPropertyPicker(Labels / Status / Priority / Project)` |
| `1` `2` `3` `4` | `SetFocusedPriority(0..3)` |
| `m` / Shift+M | `MoveIssueNextLane` / `MoveIssuePrevLane` (no-op cross-team) |
| `t` | `MoveFocusedIssueToTeam` (opens `Modal::MoveTeam`) |
| `v` | `ToggleViewMode` (board <-> list) |
| Shift+C | `ToggleFocusedSection` |
| Shift+D | `ConfirmDeleteFocusedIssue` |

**Dashboard** (`handle_dashboard_key`, keys.rs:141): `j`/Down `FocusNextIssue`, `k`/Up `FocusPrevIssue`, `h`/Left `FocusPrevLane` (group), `l`/Right `FocusNextLane`, Enter `EditFocusedIssue`; Shift+C `ToggleFocusedSection` (inline in app.rs:5470, not keys.rs). Note it reuses the board's focus messages. Board-only keys (c, n, e, s, p, m, t, v, 1-4, Shift+D) do **not** work on dashboards (`on_board` is false) though the reused focus state exists.

**Inbox** (`handle_inbox_key`, keys.rs:164): `j`/Down `InboxMove(1)`, `k`/Up `InboxMove(-1)`, `r` `InboxMarkRead`, Shift+R `InboxMarkAllRead`, `f` `InboxToggleFilter`, Enter `InboxOpen`.

**Issue detail** (`handle_issue_detail_key`, keys.rs:210): `e` `EditIssueDescription`; Esc `StopEditingIssueDescription` (only while `editing_description`); `a` `PickAttachmentFiles`; `l/s/p/j` `OpenPropertyPicker(...)`; `/` `ToggleProperties` (shadows global `/` -> Shortcuts).

**Project detail** (`handle_project_detail_key`, keys.rs:240): `e` `EditProjectDescription`; Esc `StopEditingProjectDescription` (while editing); `/` `ToggleProperties`. No `a`, no picker letters.

**Dependency maps**: Esc -> `CloseDependencyMap` / `CloseProjectDependencyMap` (inline, app.rs:5436-5448). Not in keys.rs and not in GROUPS.

## 5. Modal and overlay bindings

| Context | Keys | Action | Source |
|---|---|---|---|
| Any modal | Esc | `CloseModal` (special-cases per modal: RestartConfirm "Not now", QuitConfirm reply, DeleteLabelConfirm -> Labels, ProjectForm-from-issue -> IssueForm) | keys.rs:15, app.rs:7669 |
| Command palette | Down / Up | `PaletteMove(+1/-1)` | keys.rs:16-21 (the input is `list_keys()`, so bare arrows pass through, `undo_input.rs:355,445`) |
| Command palette | Enter | `PaletteSubmit` (text input `on_submit`) | views/command_palette.rs:26 |
| Command palette | Cmd+T | `PaletteOpenInNewTab` | keys.rs:24. Overloads global Cmd+T (new Tab) |
| Property picker | Up/Down, Enter | `PropertyPickerMove(+-1)`, `PropertyPickerSubmit`; modifiers must be empty | keys.rs:121; its filter input also has `on_submit` Enter (property_picker.rs:470) |
| Lightbox | `o`, Right, Left | `OpenLightboxExternally`, `LightboxStep(1/-1)` | keys.rs:263 |
| Confirm modals (Quit, Restart, TabClose, TerminalClose) | Enter | `QuitConfirmed` / `RestartConfirmed` / `Tab(CloseConfirmed)` / `Terminal(CloseConfirmed)` | app.rs:5413, 4848. Other confirms (delete issue, label, dashboard...) have no Enter accept |
| Issue picker (dependency mode) | Tab / Shift+Tab | `CycleDependencyKind(!shift)` | app.rs:5397 |
| Forms (issue, project, recurring, dashboard, group, Settings > Connection) | Tab / Shift+Tab | step through `form_tab_order`; text selected on arrival | app/form_keys.rs:150-175 |
| Form chip focused | Enter, Space, Down | open its dropdown | form_keys.rs:178 |
| Form dropdown open | Up/Down, Enter/Space, Esc, Tab | move cursor, pick, close (and refocus chip), close and move on | form_keys.rs:155-171 |
| Dropdown overlay widget | Esc | `on_dismiss` | views/dropdown.rs:228 (unless `keyboard_escape`) |
| Context-menu overlay | Esc | close | views/context_menu.rs:215 |
| Esc cascade (non-modal) | Esc | grip cancel, chip cancel, rename cancel, hover-card close, autocomplete close, in that order | app.rs:5362-5392 |
| Cmd+click anywhere | n/a (modifier on a click) | `OpenInNewTab` for what the click would open | app.rs:5319 |

## 6. Text input / editor bindings (not ours to remap by default)

- **text_input** (iced 0.14, `iced_widget-0.14.2/src/text_input.rs:901+`): Cmd+C/X/V/A, arrows, Home/End, word jumps, Backspace/Delete, Enter -> `on_submit`, Esc unfocuses. Uses `key.to_latin(physical_key)`, so it is layout-independent. Captures typed characters, so plain-letter page shortcuts never fire while one is focused. Cmd chords whose letter it does not handle (K, T, W, P, J, B, ...) are not captured and still reach the global listener.
- **`UndoInput` wrapper** (`undo_input.rs:422-460`): Cmd+Backspace deletes to line start; Up/Down go to start/end of text (Cmd+Up/Down too); a `list_keys()` input leaves bare Up/Down to the app. Cmd+Z / Cmd+Shift+Z are handled globally via `TextKey` (app.rs:4870, 5339), not inside the widget.
- **text_editor** (`undo_editor.rs:312-376` `undo_key`, `with_undo`): Cmd+Z / Cmd+Shift+Z undo/redo, Cmd+Backspace delete to line start, Cmd+Up/Down to document start/end (Shift selects). Unfocused editors answer nothing (JRST-568).
- **Description/comment editors** (`views/issue_detail.rs:1004 editor_binding`): Cmd+Enter submits (when a submit message is given). While the `@`/`#` autocomplete is open: Up/Down and Ctrl+P/Ctrl+N move the highlight (`MoveSuggestion`), Tab and plain Enter `AcceptSuggestion`, Esc is left to the app (app.rs:5384). `paste_image_binding` (issue_detail.rs:1050): Cmd+V with an image-only clipboard sends the paste-image message.
- **Title editors** (`issue_detail.rs:1906`, `project_detail.rs:970`): Enter -> `CommitIssueDetail` / `CommitProjectDetail`.
- **Single-line inputs with `on_submit`** (Enter): palette, property picker, labels create/edit, group form, date picker, issue-detail fields, save-view prompt, Terminal rename (`RenameSubmit`), etc. (`grep on_submit`).

## 7. Terminal-focused bindings (`terminal/input.rs:48 route`)

While a Terminal has focus (and no modal), the global table is replaced. Keys are matched by **physical code** (`Code::KeyJ`), not by logical character. Everything not listed is sent to the program.

| Keys | Route | Equivalent app action |
|---|---|---|
| Cmd+J / Cmd+Shift+J | `ToggleFocus` / `Hide` | same as global |
| Cmd+K | `Palette` | `OpenCommandPalette` |
| Cmd+V | `Paste` | terminal-only (global Cmd+V is the text widgets') |
| Cmd+C | `Copy` selection | terminal-only; Ctrl+C goes to the program (input.rs:15) |
| Cmd+1..9 | `Tab(n)` | `Tab(Focus)` |
| Cmd+W, Cmd+T, Cmd+Shift+T | `CloseTab`, `NewTab`, `ReopenTab` | same as global |
| Cmd+[ / Cmd+] , Cmd+Option+Left/Right | `CycleTab` | same as global |
| Cmd+B | `ToggleSidebar` | same |
| Cmd+P | `NextNeedsYou` | same |
| Cmd+Shift+L / Cmd+Shift+U | `ToggleClaudePanel` / `OpenSessionArchive` | same |
| **Cmd+Shift+] / Cmd+Shift+[** | `CyclePane(+-1)` | **terminal-only**: `panel.cycle_focus`; no global equivalent, not in GROUPS |
| Cmd+Backspace / Cmd+Left / Cmd+Right | send `^U` / `^A` / `^E` | macOS line editing (input.rs:102) |
| Option+Left / Option+Right | send `ESC b` / `ESC f` | input.rs:110 |
| Any other Cmd chord (incl. Cmd+Q, Cmd+F, Cmd+Shift+F, Cmd+Shift+P) | `Ignore` | never reaches the shell; **Cmd+F/Search, Shift+letter page keys and `,` are unavailable while a Terminal has focus** |
| Esc | sent to the program, except while a panel move (grip) or chip drag is active, when it cancels it | state.rs:1031 |

Sequences: the shell and TUI programs inside the Terminal receive their own sequences, but **the app has no multi-key sequences** (no chords like `g g`, no leader keys). Every binding above is a single key press with modifiers. The only "sequence-like" behaviours are mode-based: `e` then Esc in detail pages, Tab order in forms, and Cmd+K then typing in the palette.

## 8. Menu bar and platform-owned keys

- Custom menus **View / Go / Terminal** (menu_bar.rs:78-116): every `Entry::item` has `key: None`; items fire the same Messages as the keys but show no accelerator. The module documents the rule: a menu key equivalent is matched by AppKit before winit and would both double-fire next to keys.rs and steal Terminal keystrokes, so `keys.rs` owns every shortcut (menu_bar.rs:11-27). `KeyEquiv::cmd/cmd_shift` are `#[allow(dead_code)]`, unused.
- **Menu-owned (AppKit)**: Window > Minimize **Cmd+M** (menu_bar.rs:316; Zoom and Bring All to Front have no key); Edit > "Emoji & Symbols" **Ctrl+Cmd+Space** (`emoji_palette.rs:91-98`).
- **Cmd+Q / Dock Quit**: AppKit `terminate:` routed through `quit.rs` to `QuitRequested`; winit's default app menu supplies the Quit (and Hide Cmd+H, Hide Others) items. These come from winit, not our source; I did not find them in `src/` and have not verified at runtime.
- The window close button maps to `QuitRequested` (app.rs, `close_requests`).
- Tests pin the boundary: `menu_owned_shortcuts_never_collide_with_keys_rs`, `the_shortcuts_keys_rs_owns_have_no_menu_equivalent` (menu_bar.rs:~420-470).

## 9. Counts

- Global (`handle_key_press`, not in a modal): 23 distinct bindings (Cmd+F, K, P, Shift+U, W, T, Shift+T, B, Shift+L, Shift+J, J, Shift+L/I/P/S, `,`, `?`, `/`, Cmd+[, Cmd+], Cmd+Opt+Left, Cmd+Opt+Right, Cmd+1-9, Esc).
- Board: 20 (4 arrows, Enter, e, c, n, l, s, p, j, 1-4, m, M, t, v, C, D).
- Dashboard 10 (hjkl, 4 arrows, Enter) + Shift+C. Inbox 8. Issue detail 7 (+Esc while editing). Project detail 2 (+Esc). Dependency maps 1 (Esc).
- Modal/overlay: roughly 25 across palette, pickers, lightbox, confirms, form Tab/chip/menu.
- Terminal route: 19 app-owned chords plus 5 line-editing remaps.
- Native: 3 (Cmd+M, Ctrl+Cmd+Space, Cmd+Q) + winit defaults.
- Total distinct (key, context) pairs: about 100, spread over 6 files and 4 mechanisms.

## 10. Conflicts and overloads

Same key, different action by context (the intended use of contexts):

| Key | Meanings |
|---|---|
| `j` | Board/Issue detail: Project picker; Dashboard: next row; Inbox: next row; Terminal: sent to shell |
| `k` | Dashboard/Inbox: previous row; no meaning on the Board |
| `l` | Board/Issue detail: Labels picker; Dashboard: next group; Shift+L: Labels page |
| `e` | Board: edit issue; Issue/Project detail: edit description |
| `f` | Inbox: filter; Cmd+F: search |
| `r` / Shift+R | Inbox only |
| `/` | Global: Shortcuts page; Issue/Project detail: toggle properties |
| `c` / Shift+C | Board create / collapse section; Dashboard only has Shift+C; Cmd+C copy (Terminal only) |
| `p` / Shift+P / Cmd+P | Priority picker / new project / next Needs-you Terminal |
| `t` / Cmd+T / Cmd+Shift+T / palette Cmd+T | Move to team / new Tab / reopen Tab / open result in new Tab |
| `s` / Shift+S | Status picker / Sync now |
| `n` / `c` | Duplicate: both create an issue |
| Esc | At least 12 distinct meanings (section 5), resolved by an ordered if-chain |
| Enter | Board/dashboard edit issue, Inbox open, confirm-accept, picker submit, palette submit, form chip open, editor commit; context chosen by ordering in app.rs |
| Tab | Form field step, dependency-kind cycle, autocomplete accept |
| Cmd+Up/Down | Document start/end in editors/inputs |
| Cmd+Left/Right | Tab-unrelated; sent as `^A/^E` in Terminals |

Genuine hazards:

- **Cmd+K, Cmd+W, Cmd+T... only match lowercase `"k"`, `"w"`, `"j"`** (keys.rs:42, 45, 57) while others match both cases (`"f"|"F"`, `"p"|"P"`). Whether Cmd+Shift+W / Cmd+Shift+K deliver `"W"`/`"K"` depends on iced's `key` vs `modified_key`; the code's own comment (keys.rs:33) says Shift gives uppercase. Inconsistent and untested, so a keymap must define case/shift normalisation.
- **Cmd+F fires on Cmd+Shift+F too** (no shift guard, keys.rs:41).
- **Cmd+Shift+J matches before Cmd+J only because of arm order** (keys.rs:54 vs 57); `"j" if command` would also match shift if lowercase were delivered. Arm order is semantics.
- **Layout dependence**: keys.rs uses logical characters (`Key::Character`), `terminal/input.rs` uses physical codes, text_input uses `to_latin(physical)`. On a non-QWERTY layout the same chord can mean different physical keys in the app vs the Terminal. Cmd+Shift+] arrives as `"}"`logically on US layout, which is why the terminal table uses `Code::BracketRight` instead.
- **Doubled tables**: the Terminal table in `input.rs:48` duplicates 17 global chords by hand and must be kept in sync with `keys.rs`; tests assert it but nothing generates it. Cmd+Shift+] / [ exist only there.
- **Inline binding outside keys.rs**: dashboard Shift+C (app.rs:5470), Esc on dependency maps (app.rs:5436), confirm Enter (app.rs:5413), Tab in IssuePicker (app.rs:5397), form keys (form_keys.rs), editor/autocomplete keys (issue_detail.rs:1004).
- **Dead while any modal is open**: all global chords, including Cmd+K (can't switch from one modal to the palette) and Cmd+W. Intended but implicit.
- **Plain letters rely on "no text field captured the event"** (app.rs:4864). A focused editor suppresses them, but unfocusing is by clicking/Esc; `update_unless_focus_elsewhere` (app.rs:5455) papers over a gap for detail pages.
- Board `j`/`k`/`h`/`l` vim navigation described in older notes does **not** exist on the Board (only arrows); it exists on Dashboard and Inbox (`j`/`k`), where `j` has a different meaning than on the Board.

## 11. `shortcuts.rs GROUPS` vs real bindings (`src/shortcuts.rs:21-102`)

`GROUPS` is display-only; `views/shortcuts.rs:13` renders it. The module comment says the bottom bar's hint text also lives there, but no such text exists in the file. The only tests assert a few entries exist and none is blank, not that they match `keys.rs`.

Drift (code does X, `GROUPS` says Y):

1. Search: code is Cmd+F **and** Cmd+Shift+F (`keys.rs:41`); GROUPS lists only Cmd+Shift+F (`shortcuts.rs:26`).
2. `/` (plain): opens Shortcuts globally and on Board; GROUPS lists only `?` for the Shortcuts page.
3. Dashboard group is **missing**: hjkl/arrows/Enter and Shift+C (app.rs:5464-5476).
4. Dependency maps: Esc to return is missing.
5. "Board and list" says Esc and navigation but omits that `n` is an alias (it lists "c / n", fine) and that Enter and `e` both edit; lists `Enter` as "Open the focused issue" while the code sends `EditFocusedIssue` (same message as `e`; on Dashboard Enter also edit/open).
6. Palette: lists Cmd+T in the Global row text but not Up/Down/Enter; lightbox (`o`, arrows) is missing entirely.
7. Confirm modals Enter-accept, form Tab/Shift+Tab, chip keys, autocomplete Up/Down/Tab/Enter/Ctrl+P/Ctrl+N, editor Cmd+Enter are missing.
8. Terminals group omits terminal-only Cmd+C / Cmd+V and Cmd+Shift+] / [ (pane cycle), Cmd+Backspace/Left/Right and Option+Left/Right remaps, and that most app chords are unavailable when a Terminal has focus.
9. "Global" lists S, P, L, I, `,` as bare capitals ("S", "P"), which do mean Shift+letter (`shifted`); it also says `L` = "Labels page", ok. But `GROUPS` row "Pickers" Esc/Enter/arrows duplicate Modals, fine.
10. Pickers row "Esc Close" is true; the `PropertyPicker` letter-keys do not exist inside the picker.
11. Cmd+Shift+L is listed under Terminals though it is global (and Terminals-focused); Cmd+Shift+U likewise. Grouping is by feature, not by context.

The Shortcuts page also does not mention that Cmd+M, Cmd+Q, Ctrl+Cmd+Space are OS-owned.

## 12. Observations for named actions and contexts

1. **There are two key tables with different key models.** keys.rs matches logical characters on iced `Key`; the Terminal matches physical `Code`. A keymap file needs one key representation (probably a normalised `(modifiers, key)` with an explicit choice of logical vs physical) and the Terminal route should consult the same map instead of a hand-copied one. Ideally "app-reserved chord while Terminal focused" is a flag per action.
2. **Messages are not stable action names.** Several shortcuts map to messages that carry data (`Tab(Focus(i))`, `SetFocusedPriority(0..3)`, `OpenPropertyPicker(Field)`, `Terminal(...)`, `PaletteMove(i32)`, `Cycle(-1)`). Action names need parameters, e.g. `tab.focus(n)`, `issue.set_priority(1)`, `picker.open(status)`; or fixed instances (`tab.next`, `tab.prev`) that the table expands. Cmd+1..9 are nine bindings of one parameterised action.
3. **The same Message is bound in many contexts and has aliases**: `FocusNextIssue` (j, Down on dashboard; Down on board), `EditFocusedIssue` (e, Enter), `CreateIssue` (c, n), `Tab(Cycle)` (4 chords), `InboxMove`. Keymaps must allow many keys per action and one key per action per context.
4. **Contexts are implicit.** They are composed from `View`, `Modal` variants, focus owner (Terminal, Claude panel, text input, form chip) and sub-state (`editing_description`, autocomplete open, drag active). A keymap needs an explicit, small context set with a precedence order, mirroring the current if-chain: roughly `terminal` > `text-input` > `form` > `modal:<kind>` (palette, picker, lightbox, confirm) > `page:<view>` > `global`. The Esc cascade (12+ meanings) is the clearest case where precedence is behaviour; it is better kept as code-defined "dismiss" with a single bindable `ui.dismiss` action rather than 12 user-visible actions.
5. **"Captured by a focused widget" is a context but not a visible one.** Plain-letter bindings only work because text widgets capture first. A keymap should declare which bindings are allowed in text-input context (modifier-bearing chords like Cmd+K) versus which must never fire there (plain letters, which the engine should refuse to bind globally).
6. **Modal gating is global and absolute.** While a modal is open all global chords are dead. If users can rebind, decide whether "global" actions can be marked `works_in_modal` (e.g. Cmd+K inside another modal) rather than hard-coding.
7. **Reserved set**: Cmd+Q, Cmd+M, Ctrl+Cmd+Space, Cmd+H (AppKit/winit) and the Terminal-inherited rule (no plain/Ctrl/Alt chords may be bound to app actions while a Terminal can hold focus; menu_bar.rs documents it). A loader should reject or warn on these. Terminal pass-through keys (Ctrl+C, Esc, everything unlisted) must not be bindable at `global`.
8. **Single source of truth for display.** `GROUPS` already drifts; deriving the Shortcuts page, the menu-bar accelerator hints and the palette's hints from the action table would remove the whole drift list in section 11. Menu items already map to the same Messages, so menu `key: None` could become "display the user's current binding" while keeping `keys.rs` as the single dispatcher (to avoid the AppKit double-fire problem).
9. **Case/shift normalisation, multi-key support, and keyboard layouts** are all currently ad hoc (section 10). There are no sequences today, so the keymap format may defer chords-of-keys, but the data model should leave room (a binding is a list of key steps).
10. **Where Messages have preconditions** (`CreateIssue` blocked on cross-team Dashboard, lane moves no-op cross-team, `update_unless_focus_elsewhere`), these live in `update`, not in the key layer; actions can stay as-is, and the keymap only needs to name them.
