<!-- last-sha: 1d5c4fb9ae2f0028b66a8a2fc89a87f05c47be81 -->
# What's new

## 0.26.0 · 2026-12-17
- **Move an issue to another team.** The issue form now has a team chip with a search field, so you can make a new issue in any team or move an existing one when you edit it. The lane keeps its name if the new team has one, the assignee stays if they're on that team, and labels are cleared because each team has its own. A new sub-issue always stays in its parent's team.
- **Go back with Cmd+Left.** Each Tab now remembers where it's been, so Cmd+Left (or Go → Back) takes you to the previous page, like a browser.
- **Filter by who created an issue.** The filter panel has a new Created by section, and Saved views keep it.
- **Your phone shows the git bar.** A paired phone's Terminal view now shows the same git bar you see on the Mac.
- **Fixes.** A Tab whose issue or project was deleted or moved to another team now says it has moved and asks you to close the Tab. Opening a notification in a new Tab no longer leaves you with a second Inbox Tab. Scrolling over an open menu no longer scrolls the page behind it.

## 0.25.2 · 2026-12-15
- **Your phone hears "A Terminal needs you" wherever it is.** While you're signed in, your Mac now passes that alert to JAIT, so a paired phone is told even when it isn't connected to the Mac at that moment. If you're away from the Mac it goes out straight away; if you've been using the Mac recently, JAIT waits a minute and sends it only if the Terminal still needs you.
- **Project IDs on your phone.** The phone's projects list and project page now show each project's ID next to its name, once the project has synced.

## 0.25.1 · 2026-12-12
- **Pick a project from any team.** The Project picker on the issue form and issue page now opens a menu with a search field: it lists No project and your team's projects, with Other teams › to drill into another team's. Typing searches every team's projects at once. Completed and cancelled projects are hidden unless the issue is already in one.
- **The window opens where you left it.** JAIT remembers the window's last size and position and reopens there.
- **Start a Terminal from your phone in a new Tab.** A paired phone can ask your Mac to open a Tab for a team or project, and its Terminal starts in that Tab's saved folder. Typing from a phone also keeps up better on a slow connection.
- **Exited Terminals close.** A Terminal whose shell exits on its own (`exit` or Ctrl-D) now closes, Pane and all, instead of waiting for you to Restart it.
- **Inbox and git bar fixes.** Opening the Inbox now switches to its own Tab instead of replacing the page you were on. Clicking the git bar's counts opens the changed-files list again, the bar says "conflicts" rather than "conflicted", and long paths in the changed-files list scroll sideways instead of hiding the line counts.

## 0.25.0 · 2026-12-10
- **Terminals keep running after you quit.** Terminals now run in a small background helper rather than inside the app, so quitting JAIT, or the app crashing, no longer ends them. Reopen JAIT and they're where you left them, scrollback included. The first time, JAIT asks whether to keep Terminals running in the background and adds a helper under System Settings → Login Items. Choose Not now and Terminals run only while the app is open. You can change this, or Stop all Terminals, in Settings at any time. While any Terminal is running, your Mac won't go to sleep on its own.
- **Stopping, crashes and updates handled.** With background running off, quitting asks before stopping a busy Terminal. Closing a tab stops its Terminals. A Terminal whose shell exits stays in place, marked as exited, until you Restart it. If the helper crashes, the Terminals it ended say so and offer Restart, and JAIT stops reconnecting after repeated crashes. After an update, Restart Terminals to update moves your Terminals onto the new version whenever you're ready.
- **Pair a phone with your Mac.** Settings → Pair a phone shows a QR code that links a phone to this Mac over Tailscale so it can see and type into your Terminals. Each new phone waits until you Approve it, and you can remove one from the Paired devices list at any time. Signing in to Tailscale with a different account unpairs every phone. While a phone is typing into a Terminal, the Mac shows an On device badge and fits the screen to the phone's size until you type again. Sign in a phone shows a separate QR code that signs a phone in to your JAIT account.
- **Tidier confirm dialogs.** Confirm and delete dialogs no longer stretch across wide windows.

## 0.24.0 · 2026-12-06
- **A Claude panel beside your terminals.** Each tab can open a full-height Claude panel to the right of its terminals that shows a Claude Code session as it runs: each turn and its steps, with Subagents you can drill into and back out of. By default it follows whichever terminal you're focused on, including after `/clear` or `--resume`; click its chip to pin it to one session instead, which stays put even after that session ends. Open it with Cmd+Shift+L, its button on the terminal panel, View → Claude Panel or Cmd+K (which also lists live sessions to pin). Drag its left edge to resize it, and the tab remembers whether it's open and how wide.
- **See context, cache and cost at a glance.** Gauges at the top of the Claude panel show how full the session's context is, its cache hit rate and its estimated cost. Click one for the detail: what's using the context and when it was compacted, cache totals and misses, or cost by model and type.
- **Session archive.** Cmd+Shift+U (or View → Session Archive) opens a tab with every Claude session this Mac has seen, including ones that ran while the app was closed. Chart tokens or estimated cost over a range of your choice, split by session, Subagent, model or folder, or switch to a calendar heatmap; click a bar, day or week to narrow everything to it. Filter by folder or model, search your sessions, and open one for its token chart, Subagents and, while Claude Code still keeps it, its transcript. Costs are estimates.
- **Plan usage in the bottom bar.** Set up Usage in Settings and the bottom bar shows how much of your Claude plan you've used, with when the 5-hour and weekly allowances reset; hover it for meters and countdowns. Removing it in Settings puts your previous Claude Code status line back.
- **Real Mac menus.** The menu bar now has Go, Terminal, View and Window menus for moving around, managing terminals and opening pages, and the Debug menu is gone. Press ? (or View → Shortcuts) for a Shortcuts page in its own tab.

## 0.23.0 · 2026-12-05
- **See every terminal at a glance.** A new Terminals section at the bottom of the sidebar lists the open terminals in all your tabs, grouped by what they're doing: Needs you (waiting on a prompt, failed, or finished with something to read) first, then Working, then Idle. Each row shows a colored status dot, what the terminal is on, and how long it's been in that state, and Claude Code sessions get the Claude mark. Click a row to jump to that terminal in its tab. You can collapse the section, and the app remembers that you did.
- **Jump to what needs you.** Cmd+P goes to the next terminal that Needs you. The command palette has a command for it too, lists terminals that Need you first before you type anything, and finds any open terminal by name when you search.
- **Projects shared across teams.** Issues in another team's project now show that project as "KEY · Name", and project pages sort issues by team, then number. An issue whose project or assignee belongs to a team you don't sync keeps them, and your own edits to that issue no longer clear them on the server.

## 0.22.0 · 2026-12-05
- **Copy images.** Right-click an image in the full-screen viewer, or an image attachment's thumbnail, and choose "Copy image" to put it on your clipboard. Pasted images without a file type now open in Preview instead of TextEdit.
- **Emoji & Symbols everywhere.** Ctrl+Cmd+Space (or Edit → Emoji & Symbols) opens the Mac's emoji viewer, and what you pick goes into whichever text field you're typing in.
- **Know where a terminal is.** The bar under a terminal now leads with the name of the folder it's in (hover for the full path), even outside a git repository, so a terminal pulled in from another tab still tells you which project it's in. A terminal that belongs to a team also shows a chip with the team's identifier; click it to jump back to that team's board.
- **Notifications open in a new tab.** Pressing Enter on a notification opens its issue in a new tab, leaving your Inbox where it was.
- **Fixes.** On narrow panels, a long parent issue title on a sub-issue now wraps instead of squeezing the Change and Remove buttons.

## 0.21.0 · 2026-12-04
- **Git in the terminal.** When a terminal is in a git repository, a bar under it shows the branch, how far it's ahead of or behind its remote, any merge or rebase in progress, and counts of staged, modified, untracked and conflicted files. Click the counts for a list of changed files with their line counts. If the branch name points at an issue, a chip opens that issue.
- **Settings in its own tab.** Settings now opens as a page in a tab of its own, with its sections listed down the left.
- **Hide board columns one by one.** When grouped by status, the Display menu lists each column with a checkbox, so you can hide any column, empty or not.
- **Pasted images, tidier.** A pasted image now shows as a short `[image 1]` tag in the text box instead of a long link, and comment boxes show thumbnails of their pasted images underneath. Images that are still uploading appear dimmed once posted.
- **The app remembers where you were.** Relaunching reopens the tab you last had open, and the sidebar keeps the same teams expanded.
- **Fixes.** The Filter and Display menus open next to their buttons. Up and Down arrows in text fields jump to the start or end of the line. Hovering issues or using shortcuts no longer scrolls the page back to the top, and long project titles wrap.

## 0.20.0 · 2026-12-03
- **Put the terminal panel on any side.** The terminal panel can now dock on the left as well as the bottom or right. Drag its grip to another edge of the window, or pick a Dock row in the panel's menu or in Cmd+K. While it's docked on a side, an issue's or project's Properties move into the page so everything still fits.
- **Drag terminals between panes.** Drag a terminal's chip onto a pane to swap it in or show it there, or drop it on a pane's edge to split that pane. Spots where a drop won't work, like a fifth pane, turn red and say why. Press Esc to cancel a drag. When every pane is in use, a new terminal takes the focused pane and the one it replaces goes back to the strip, and closing or moving a terminal out closes its empty pane.
- **Terminal commands in Cmd+K.** The command palette now has Split Terminal and Unsplit commands, and typing "Show" followed by a terminal's name puts that terminal in the focused pane.
- **Sidebar on the right.** A new setting moves the sidebar to the right side of the window, or type "Move sidebar" in Cmd+K. When it's collapsed there, a button at the right end of the tab bar brings it back.
- **Tidier project pages.** Links and spacing on a project's page now match an issue's page.

## 0.19.2 · 2026-12-03
- **A more native look.** The page now sits in a rounded panel on the window background, and the terminal panel and its panes get panels of their own, the way macOS apps look. The title bar is taller with the window buttons moved in from the corner, and the sidebar and bottom bar sit straight on the window background. Scrollbars stay hidden until you point at something that scrolls.
- **Calmer issue pages.** An issue's Activity shows its five most recent changes, with "Show all" to see the rest, and comments always show. Dependencies that were added and then removed again are left out. Secondary links like "Dependencies" and "+ Attach file" stay dim until you hover them.
- **Clearer breadcrumbs.** An issue opened from a team page, like the Board, Roadmap or a project, shows that page's trail, so the path no longer appears twice. Click any part of the trail to go back to it. The Back button is gone.
- **Modals block what's behind them.** While a dialog is open, the page behind it no longer reacts to clicks, hovering or scrolling.
- **Team icons match your theme.** Team icons in the sidebar take their colors from your theme, with readable letters in every theme, and each team keeps the same color every time you open the app.

## 0.19.1 · 2026-12-03
- **Command palette opens a new tab.** Choosing a page in Cmd+K (an issue, project, team page, saved view or Dashboard) now opens it in a new tab, so the tab you're in and its terminals stay just as you left them. Commands like toggling the sidebar or opening Settings still act right where you are.
- **Sidebar keeps up.** When the tab you're in moves to another team, the sidebar now follows and expands that team.

## 0.19.0 · 2026-12-03
- **Tabs that stay put.** Clicking around now stays in the tab you're in. Press Cmd+T to open a new tab on the page you're looking at, or Cmd+click an issue, project or sidebar page (or use its "Open in new Tab" menu) to open it in a new tab. In the command palette, Cmd+T opens the result in a new tab. Cmd+[ and Cmd+] switch between tabs.
- **Terminals belong to tabs.** Each tab now has its own terminals, and they show on cross-team pages like Dashboards too. The count of open terminals moves from the sidebar to the tab bar. Closing a tab stops its terminals, and reopening it brings them back with the same panel layout. You can also pull a terminal from another tab into the one you're in. On cross-team pages the folder button explains that folders are set per team.
- **Split terminals.** The split button grows one pane into two, then four, each with a new terminal. Splits stay grouped, so picking any terminal in one brings the whole split back, and "Unsplit" in the panel's menu returns to one pane. Cmd+Shift+[ and Cmd+Shift+] move between panes.
- **Double-click the title bar (yes, Kevin, this one's for you).** Double-clicking the top of the window now does what your Mac is set to do (zoom, minimize or nothing), and double-clicking again restores the window. Kevin double-clicked that bar so many times hoping something would happen that we finally gave in.
- **Polish.** Team icons in the sidebar use softer colors that fit your theme, with easier-to-read letters, and spacing around groups is tidier. A tab on a team or Dashboard that has since been removed now opens Home at launch and keeps its terminals.

## 0.18.0 · 2026-12-03
- **Paste images into issues.** Press Cmd+V with an image copied to drop it straight into a new or existing issue's description. If you close a new issue without saving, its pasted images are discarded. Pasting while a terminal has focus goes to the terminal, not the issue.
- **Resize terminal panes.** Drag the dividers between terminal panes to give one more room, and JAIT remembers the sizes. The numeric keypad now works in terminals too.
- **Project pages fit any width.** The projects list adapts when space is tight, such as with the terminal panel open: less important columns drop off first and the controls wrap onto two lines. On a project's page, hovering over an issue shows its labels.
- **A tidier sidebar.** Team rows are all the same height, long team names are shortened instead of pushing things aside, the arrow beside a team's name expands or collapses it, and each team's pages line up neatly beneath it.
- **Cmd+Delete in comments.** Cmd+Delete now deletes back to the start of the line while writing a comment, like elsewhere on macOS.

## 0.17.0 · 2026-11-26
- **Resize the sidebar.** Drag the sidebar's right edge to make it wider or narrower, and JAIT remembers the width. Double-click the edge to go back to the default.
- **Easier-to-read text.** Dimmed and secondary text across the app, from forms and Settings to labels, toasts and the CSV import, now has more contrast so it's easier to read.
- **Terminals named after their team.** New terminals in a team's tab are named after the team, like "JRST", then "JRST 2", instead of "Terminal 1".
- **Tidier updates.** Updates are now prepared in your Caches folder instead of a hidden folder in Applications, and that leftover folder is cleaned up.

## 0.16.0 · 2026-11-25
- **Unread badge on the Dock icon.** A red dot appears on JAIT's Dock icon while you have unread notifications. When the sidebar is hidden, a red dot on its show-sidebar button does the same job, since the Inbox count can't be seen.
- **Jump to a team's pages from the command palette.** Typing a team's name or identifier in Cmd+K now lists that team first, above issues that only mention it, with its Projects, Roadmap and Recurring issues pages right under it. Type more to narrow it down, like "jrst road" for that team's Roadmap.
- **Search finds closed issues.** Searching now includes completed issues even when completed issues are hidden from the board.
- **Sidebar follows your tab.** Switching to a team's tab expands that team in the sidebar and collapses the others, so you can always see where you are.

## 0.15.0 · 2026-11-25
- **What's new, in the app.** A "What's new" button at the bottom of the sidebar opens this changelog, and shows which version you have. You can also type "What's new" in the command palette. Import CSV has moved into each team's menu in the sidebar.
- **Get around forms with the keyboard.** Tab and Shift+Tab move through the fields of the issue, project, recurring issue, dashboard, group and Settings forms. On a dropdown, Enter or Space opens it, the arrow keys pick an option and Esc closes it. New issues open with the cursor already in the title.
- **Tidier board cards.** Cards now match the web app: titles show up to two lines, properties wrap onto at most two rows, and every card has a consistent height. A red icon marks an issue that's blocked, a yellow one marks an issue that blocks others, and hovering over it shows the counts.
- **Smoother scrolling.** Small sideways drift from trackpads and smooth-scrolling mice no longer slides the board while you scroll a lane, and a sideways swipe no longer nudges lanes up or down. In swimlanes, scroll bars now stay inside the board and the column headers follow as you scroll sideways.
- **A calmer sync indicator.** The status bar shows a small icon (spinning while syncing, a check when done, a warning when something's wrong) and the time since the last sync, without shifting as it updates. Hover over it to see the full status and how many changes are waiting.
- **Old update errors clear.** Once a later update check or download works, the earlier update error goes away instead of staying on screen.

## 0.14.1 · 2026-11-25
- **Label changes stick.** Adding or removing labels on an issue, from the label picker or the issue form, now saves every time. Before, the change could quietly fail to save. If saving ever fails now, you'll see a message instead.
- **Board stays put with smooth-scrolling mice.** Mice whose drivers add a little sideways movement to each scroll, such as those set up with Logi Options+, no longer nudge the board sideways when you scroll up or down a lane.

## 0.14.0 · 2026-11-25
- **Board display matches the web app.** Empty columns are now left off the board unless "Show empty columns" is on, whatever you group by, and they're listed in a "Hidden columns" strip beside the board so they don't just vanish. Empty rows work the same way with "Show empty rows". The Display panel's options wrap neatly to fit its width.
- **Accurate "behind schedule".** Project burndown charts and Roadmap cards now work out whether a project is behind from its current issues and today's date, so finishing work clears the warning right away instead of waiting for the next sync.
- **Clicking away saves your edit.** Clicking outside an issue or project field you're editing, like the description, title or estimate, now closes the editor and saves the change.
- **Steadier board scrolling.** Scrolling past the top or bottom of a lane with the mouse wheel no longer slides the whole board sideways. Trackpad swipes and Shift+scroll still move it left and right.

## 0.13.2 · 2026-11-18
- **Undo while typing.** Cmd+Z and Cmd+Shift+Z now undo and redo in every text box, from issue titles and search fields to issue and project descriptions. Undo goes back a word at a time, and a paste is its own step.
- **Cmd+Delete in text fields.** In one-line fields, Cmd+Delete now deletes back to the start of the line (or just the selected text), like elsewhere on macOS, and Cmd+Z brings it back.
- **More dates on progress charts.** A project's burndown chart labels more dates along the bottom as space allows, not just the first and last, and marks today.

## 0.13.1 · 2026-11-17
- **Cleaner Inbox notifications.** Notifications no longer show the person's name twice (like "Ann Ann commented on…").

## 0.13.0 · 2026-11-17
- **Reopen a closed tab.** Closed a tab by mistake? Press Shift+Cmd+T, or right-click the tab bar and choose "Reopen closed tab", to bring it back where it was, on the page it was showing. You can keep going to reopen several recently closed tabs.
- **Switch tabs from the keyboard.** Cmd+Option+Left and Right move to the previous or next tab, wrapping around at either end. They work on the board and in the terminal too.
- **Move projects on the Roadmap.** Drag a project card to another lane to change when it's planned, or use the ⋮ menu on the card to pick Now, Next or Later, or remove it from the roadmap. Clicking a card still opens the project.
- **No more crash when quitting.** Quitting with Cmd+Q, from the Dock or from a script could sometimes crash the app on the way out. It now closes cleanly.

## 0.12.2 · 2026-11-17
- **A proper app icon.** JAIT now has its own icon in the Dock, Finder, Launchpad and the app switcher, instead of the generic blank one.

## 0.12.1 · 2026-11-17
- **The app is called JAIT everywhere.** The app menu's About, Hide and Quit items, and the app's name in Activity Monitor, now say JAIT instead of the old internal name.

## 0.12.0 · 2026-11-16
- **The app updates itself.** JAIT now checks for new versions when it opens, every few hours, and when your Mac wakes, then downloads and verifies the update in the background. You can turn automatic checks off, or check any time from Settings or the command palette ("Check for updates"). If the app can't install updates where it's running, you're offered the installer to download instead.
- **Know when an update is ready.** A chip in the status bar shows download progress, then turns into "ready" with the new version and its release notes. A notice offers Restart now, What's new or Later, and the Settings entry in the sidebar gets a dot. Restart now asks first if a terminal is still busy, installs the update and reopens the app, which then tells you which version you're on. If you'd rather not restart, the update installs the next time you quit.
- **Safer quitting.** Quitting from the Dock, a script, or a logout, restart or shutdown now asks first when a terminal is still running something, just like Cmd+Q. The quit dialog also mentions when an update will be installed. Enter confirms and Esc cancels these dialogs.
- **Show active or all issues on a project.** A project's Issues list has Show: All / Active chips. Active, the default, hides completed and canceled issues; All lists every issue in the project, no matter what board filters are set. The Filter button now only appears where it applies, and the Sort and Show chips wrap neatly when space is tight.
- **Clearer breadcrumbs.** A synced project's breadcrumb shows its number after its name, and issues or projects opened from another team's view show that team in the trail.

## 2026-11-12
- **Hide the sidebar.** Press Cmd+B, click the arrows at the top of the sidebar, or choose "Toggle sidebar" in the command palette to hide the teams sidebar and give the page more room. While it's hidden, a button at the left of the tab bar brings it back. Your choice is remembered.
- **People on several teams.** Members who belong to more than one team now show up on every team they're in, so their names appear on comments and they're available in pickers instead of showing as "Unknown". Comment authors who have left a team keep their names too.

## 2026-11-11
- **Send an issue to Claude from the terminal.** While a terminal panel is open, a small robot button sits next to the issue's ID on its page and on each issue row in a project. Click it to type that issue's prompt into the terminal, ready for Claude Code.
- **Properties fit beside the terminal.** On issue and project pages, when a terminal panel is docked on the right, Properties move into a compact card under the description instead of squeezing the page. The card shows the main fields first, with "More" for the rest.
- **Hide issue properties.** Press `/` on an issue page, or use the command palette, to show or hide its Properties, just like on project pages. Your choice is remembered.
- **Long issue titles wrap.** Editing an issue's title on its page now wraps long titles onto several lines instead of cutting them off.
- **Command palette improvements.** The Cmd+K palette now scrolls through long result lists, and you can open Settings from it.

## 2026-11-10
- **Calendar for date fields.** Date fields on the issue, project and recurring issue forms, and on a project's page, now have a calendar you can open to pick a day. You can still type the date if you prefer.
- **Tidier issue form.** The issue form's fields are now chips with icons, like on the web, and each one opens its own dropdown of choices.
- **Clearer terminal folders.** Saving a terminal folder now confirms where new terminals will start, and terminals you restart or reopen later follow the new folder. The panel shows whether it's using the project's or the team's folder. If a folder can't be opened, you're told the terminal started in your home folder and how to give JAIT access in System Settings.
- **Inbox dot on the tab.** The Inbox tab shows a dot while you have unread notifications.
- **Pop-ups scroll.** Dialogs taller than the window, such as Settings or the command palette, now scroll instead of getting cut off.

## 2026-11-09
- **Terminal alerts.** When a program in a terminal needs you, for example Claude Code waiting on a permission prompt, finishing, or hitting an error, a dot appears on its tab, in the terminal panel and next to the team in the sidebar. If the app is in the background you also get a macOS notification; click it to jump straight to that terminal.
- **Forms open as full pages.** Creating or editing an issue, project or recurring issue now opens a full page with Back and a breadcrumb trail, like on the web, instead of a pop-up. Leaving the page discards the draft. Labels on the issue form are now picked from a dropdown.
- **More fields on the issue form.** The issue form now has Project, Assignee, Estimate and Due date fields, and you can attach files by picking or dropping them on the page; they upload once the issue is saved. A "Create more" box opens a fresh form after you create an issue so you can add several in a row.
- **Sidebar shows where you are.** The team's Board or Projects row stays highlighted while you have one of its issues or projects open. Team sections also have more space between them, and long team names now cut off neatly on one line.
- **Fixes.** Images in issues load again, and hovering over a card no longer jumps the page back to the top.

## 2026-11-08
- **Nervosa theme.** A new dark teal-and-orange theme, available only in the desktop app. Pick it in Settings.
- **See-through window.** New Window opacity and Blur sliders in Settings let you make the app's background translucent and blur what's behind it. Changes show up as you drag. Text, cards and menus stay solid.
- **Close tabs with Cmd+W.** Cmd+W now closes the tab you're on, and closing a tab also closes its terminals. If a program is still running in one of them, you're asked before the tab closes.
- **Status changes show up right away.** Moving an issue to Done, Canceled or an in-progress column now updates the board straight away, instead of waiting for the next sync to show or hide it.
- **Sub-issues on every issue.** Each issue page now has a Sub-issues section with a done count and progress bar. You can set, change or remove an issue's parent, add an existing issue as a sub-issue, and detach a sub-issue from its parent.
- **Dependency maps.** Click "Dependencies" on an issue or project, or use the command palette, to open a map of what's blocking what. An issue's map has a Dependencies tab with a graph, a depth selector and lists of blockers, plus a Hierarchy tab that shows the issue's parent and sub-issues as an outline (also reachable from "View tree →" on the issue). A project's map shows the blockers across all of its issues.
- **Dependency lines on the board.** Turn on "Dependencies" in the board's Display menu to draw lines between linked cards, with a legend bar along the top. Hover a card to highlight its lines and the cards it's linked to, and click a linked card to open its dependency map. Back takes you to the board.
- **More detail in project burndown charts.** Hover a project's burndown chart to see a card with the date and its Scope, Started, Completed and Expected counts.
- **Clicking a tab just focuses it.** A quick click on a tab no longer sometimes starts dragging it.
- **Clickable breadcrumbs.** The team name at the top of a page now takes you to that team's board, "Projects" on a project page goes back to the project list, and "My Issues", "Inbox" or a dashboard name takes you back to where you opened an issue from. Project pages also show the project's ID once it has synced, and issue pages no longer show the Search, Filter, Display and "+ New" controls.
- **Hover cards for projects.** Hover the Project field on an issue to see a card with the project's status, progress, lead, due date and the start of its description. The card gets out of the way when you click to open the dropdown.
- **Issue page shortcuts open the sidebar.** On an issue page, `s`, `p`, `j` and `l` now open the matching dropdown in the issue's sidebar, like on the web, instead of a picker that covered the sidebar. Clicking the field again closes it.
- **Icons display properly.** Arrows, the terminal-count badge, the "⋯" menu and other small symbols in the sidebar, board and list no longer show up as empty boxes.
- **Smoother terminal cursor.** Moving the cursor in a terminal without typing, for example jumping by word with Option+Arrow, now shows the cursor's new position straight away.

## 2026-11-07
- **Board rows.** Pick a "Rows" sub-grouping in the Display menu to split the board into rows that run across every column, lined up so you can scan them side by side. Empty rows start collapsed (click a row to expand or collapse it), a new "Show empty rows" option keeps them visible, and arrow-key navigation skips collapsed rows.
- **Display menu matches the web.** The Display menu now uses the same names and order as JAIT on the web: "Columns" on the board, "Grouping" in the list, and "No grouping" and "Parent issue" as options.
- **Sort a project's issues.** The Issues card on a project page has Sort chips for Newest, ID, Status, Updated and Priority. It sorts by ID unless you pick another.
- **Your edits stick through sync.** An open issue or project no longer overwrites newer changes from the web with stale text, and edits you're making aren't lost when a sync arrives.

## 2026-11-06
- **Drag to reorder tabs.** Drag a tab to a new spot in the tab bar; a dashed outline marks where it will land.
- **Sidebar matches the web.** Your team groups from JAIT on the web now show in the sidebar, with teams you own and teams you've joined in their own sections, in the same order as on the web. Teams you administer carry an ADMIN badge, and collapsing a group is saved back to the web.
- **Paste images into terminals.** Pasting while an image is on the clipboard now reaches programs that can read it, so tools like Claude Code can pull the image in.

## 2026-11-06
- **Quick property pickers.** Hover a card or list row (or open an issue) and press `s` for status, `p` for priority, `j` for project or `l` for labels to open a searchable picker right beside it. Use ↑/↓ and Enter to choose, Escape to close; labels can be toggled several at a time, and you can create a new label straight from the search box.
- **Shortcuts match the web app.** Board shortcuts now line up with JAIT on the web: `c` creates an issue, Shift+D deletes, Shift+C collapses a section, and Shift+P / Shift+S create a project and sync. The old `h`/`j`/`k`/`l` board navigation keys are gone; use the arrow keys instead.
- **Send an issue to Claude.** With a terminal open on a project page, each issue row gets a "▶ Claude" button that types a ready-made prompt for that issue into your focused terminal.
- **Project page and terminal polish.** Project pages stack their cards neatly when the terminal panel is open and hide the search, filter and display controls that didn't apply there. A click in a terminal that jitters slightly no longer selects a stray character.

## 2026-11-05
- **Tabs.** Keep teams, projects, My Issues, the Inbox and dashboards open side by side in tabs. Switch with Cmd+1–9 or the Command palette. Each tab remembers its scroll position, search, focus, open issue, Back history and unsent comment drafts, and your tabs come back when you relaunch.
- **Built-in terminals.** Each team (and each project) gets its own terminals in a panel docked on the right. You can split the panel into two columns or a 2×2 grid, rename terminals, drag to resize, hide the panel without stopping anything, and set a working directory per team. Terminals follow your app theme and font, support mouse, selection, Cmd+C, Cmd+click links and Mac editing keys, and are restored on relaunch.
- **Safer quitting.** Closing the window or pressing Cmd+Q now asks first if a terminal is still running something, and closes every terminal cleanly.
- **Per-team display and filters.** Display options and filters are now saved per team, and My Issues gets its own.
- **Refreshed project page.** Project pages have new Burndown and Issues cards with properties you can toggle on and off.
- **Archiving removed, sync fixes.** Issue archiving is gone. Being removed from a team is now handled cleanly, and large teams load faster.

## 2026-11-01
- **Dashboards.** Build dashboards out of groups of issues drawn from teams, projects and labels. Filter by Today, Week, Hot or Open, sort them, narrow to your own issues, use the keyboard to move around, and set a dashboard as your Home page. Changes sync with the web.
- **Full Markdown rendering.** Descriptions and comments now render headings, lists (nested lists and task lists too), quotes, tables, links, inline code and syntax-highlighted code blocks. Click the text or press `e` to edit, and Escape to go back.
- **Hover cards.** Hover over an issue reference or an @mention to see a preview: status, priority, assignee, project, due date, a short excerpt, or a member's contact details and open issue count.
- **Visual polish.** The board, issue detail, projects, Inbox and dashboards have been restyled, bold and italic now work in every font, and the title bar matches your theme.
- **Access changes respected.** If your access to a team is revoked, its local copies are removed.

## 2026-10-31
- **Command palette.** Press Cmd+K to jump to any view, team, project, saved view or issue, in any team, from the keyboard.
- **Inbox and notifications.** A new Inbox with an unread badge, Unread/All filters, and keys to mark items read (`r`, `R`) or open them. Shift+I opens it from anywhere. Native macOS banners for new notifications can be turned on or off in Settings.
- **Saved views and Home page.** Your saved views from the web appear in the sidebar. You can open, create, rename, update, revert and delete them, and choose a team or view as the Home page that opens at launch.
- **Recurring issues.** See, create, edit, pause, resume and delete recurring issues, with schedules, time zones and next-run times. Issues show which recurring issue created them.
- **Attachments and images.** Attach files to issues, projects and comments by file picker, drag-and-drop, the `a` key or pasting. Images show as thumbnails and inline, with a lightbox you can step through. Failed uploads can be retried.
- **Accurate activity history.** An issue's activity now comes from the server and shows who changed what, with your unsynced edits marked as pending. The app also ships as a proper macOS `.app`.

## 2026-10-30
- **Themes and fonts.** Choose a color theme and a font in Settings. The whole app follows your choice.
- **More link types.** Dependencies can now be "relates to" or "duplicates", and issue detail groups them by kind.
- **Move issues between teams.** Move an issue to another team from issue detail, or press `t`.
- **Project discussions and comment control.** Post and reply to comments on a project, and delete comments you wrote.
- **Label and lane touches.** Rename, recolor and delete labels. Lane category icons now show on the board, in lists and in pickers.
- **Faster, sturdier sync.** Sync now only fetches what changed and adjusts how often it runs. Deletes reach the server, and edits you make while offline or after losing access stay safe and pending. A banner appears if your token is read-only.

## 2026-10-29
- **List view and My Issues.** Switch any board to a list with aligned columns and collapsible sections. A new My Issues view gathers everything assigned to you across teams.
- **Display options and filters.** Choose which properties show and filter issues by many fields. A new header bar holds Search, Display and +New.
- **@mentions and issue references.** Mention teammates and link issues with `#` (with autocomplete). Issues show where they're referenced.
- **Threaded comments and activity.** Comments support nested replies, and each issue has an activity timeline.
- **Project burndown charts, roadmap and sub-issues.** Projects get a burndown chart, the roadmap is organized into Now / Next / Later, and issues can have sub-issues.
- **Team and lane management, CSV import/export.** Create and edit teams and lanes, and import or export a team's issues as CSV.

## 2026-07-06
- **Issue detail view.** Open an issue to see and edit everything about it, including assignee and creator.
- **Labels.** Create and manage labels and add several to an issue.
- **Dependencies and comments.** Mark issues as blocking or blocked by each other, and comment on issues.
- **Projects and roadmap.** A new projects table with a detail page, plus a first roadmap view.
- **New sidebar and error messages.** A reorganized sidebar, and clear error messages, including when your sign-in stops working.

## 2026-05-01
- **Connect to JAIT.** Add your API token and server in Settings, and test the connection with one click.
- **Two-way sync.** Teams, issues and projects sync with your JAIT account. Changes you make offline go up when you reconnect.
- **Projects in the sidebar, sync status.** Projects are listed in the sidebar, and the status bar shows when you last synced.

## 2026-02-28
- **First release.** A keyboard-driven board for your issues that works offline.
