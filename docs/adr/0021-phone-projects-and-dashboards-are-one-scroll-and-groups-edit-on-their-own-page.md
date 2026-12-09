# Phone projects and Dashboards are one scroll, and groups edit on their own page

> ADR numbers follow the desktop repo (mtasks-rusty), which keeps a copy of this record.

On the phone, a project page, a team's Projects page and a Dashboard are each **one vertical scroll**. Nothing is split into sub-tabs or pagers. A project page reads like the phone's issue screen (ADR 0019): its text comes first, and its fields sit in a bar at the bottom. A Dashboard stacks its Dashboard groups. Groups can be edited on the phone, each on its own page, but whole Dashboards are created and deleted on desktop or the web. Decided in JRAN-18, under the map JRAN-1 (Map: Android app). The prototype (variant B) is attached to that ticket.

## Project page

- **Order**: the title, then the rendered description, then a **Progress card**, then three rows that each push a page: **Issues** ("N open of M"), **Dependencies** and **Activity**.
- **Progress card**: a small chart with no axes (scope, started, completed), "done/scope · %" and the days left to the target date. Tapping it pushes the **Burndown** page: headline numbers, the full chart sized to the screen width (fewer date labels when narrow, a target-date marker) and a week-by-week table.
- **Issues** pushes the project's issues as a Lane pager (ADR 0018), with the same display options page.
- **Dependencies** pushes the Project dependency map (ADR 0020). This is its only entry point on the project page.
- **Activity** pushes a page that works like the issue's 💬 Activity page (ADR 0019).
- **Fields bar** at the bottom: status, priority, lead, target date and Roadmap commitment. Tapping it opens a sheet with every project field (start date included) to change. ⋮ → Edit opens the raw-Markdown editor for the title and description, as ✎ does on an issue.

## A team's Projects page

The phone has one Projects page per team. Desktop's Roadmap is folded into it: the page is sectioned **Now**, **Next** and **Later** (each with desktop's subtitle), then **Not on the Roadmap**. Each row shows the status dot, the name, the status, the target date and a progress bar. Tapping a row opens the project. ⋮ on a row opens a sheet for changing its Roadmap commitment, which stands in for desktop's drag between Roadmap lanes. In the drawer, a team's entry has a **Projects** item under it.

## Dashboard

- **Filter**: chips across the top for Due today, This week, Urgent / High and All open, plus Mine only. Sort is in ⋮. The evaluation is desktop's (`dashboard_eval`).
- **Groups**: each Dashboard group is a card with a header tinted in its color, showing its name and count, and tapping the header collapses it. Rows show priority, Lane, key, title, due date (in red when overdue) and assignee. Desktop's team and project columns are dropped. A group with nothing matching says so.
- **Editing a group**: ⋮ on a group's header offers Edit group, Move up, Move down and Delete. Edit group pushes a full page with name, description, color swatches and the group's Sources. A team or project Source has an All / Mine switch, and ＋ Add opens a picker of teams, projects and labels. Save writes the group.
- **＋ Add group** at the bottom of the Dashboard opens the same page, empty.
- **The Dashboard's ⋮**: Sort, Collapse all, Rename Dashboard and Make this my Home page.
- **Not on the phone**: creating or deleting a whole Dashboard. Those stay on desktop and the web.
- Every edit writes locally and queues for sync, like any edit.
- **Remembered on the phone**: for each Dashboard, which groups are collapsed, plus the filter, Mine only and sort. Like the board's display options (ADR 0018), this is stored per Dashboard on the phone and never synced.

## Home page

The Home page is the first Tab's root, and where ＋ opens a new Tab (ADR 0016). It shows whatever the user's Home page is, using that screen's own design: a Dashboard as above, or a team board as a Lane pager. While the phone can't open Saved views (ADR 0018), a Home page that is a Saved view opens that view's team board with the phone's display options. A one-line notice at the top names the Saved view and says why it's showing the board. Setting the Home page from a Dashboard's ⋮ changes the user's Home page for every app, as the Home page is shared with the web.

## Considered Options

- **Sub-tabs and pagers** (variant A): the project page split into Overview | Issues | Activity, and a Dashboard paged one group per screen like the Lane pager. Dashboards would be view-only. Rejected: paging hides the other groups, and the point of a Dashboard is to see them together.
- **Hub and feed** (variant C): the project page as a progress ring over four tiles, and a Dashboard as one flat feed by due date with each row striped in its group color. Edits would happen in a full edit mode. Rejected: the feed throws away the groups the user built.
- **View-only Dashboards.** Rejected: changing a group's Sources or color is small enough to do on a phone.
- **A full Dashboard edit mode**, with rename, recolor, reorder and Sources all inline. Rejected: one page per group, reached from ⋮, keeps the Dashboard readable.
- **A separate Roadmap page.** Rejected: on a phone, sections by Roadmap commitment show the same thing without a second page.
- **Opening a Saved-view Home page's team board with no notice.** Rejected: the user would see a board they didn't choose and not know why.
- **Resetting collapsed groups and the filter on every visit.** Rejected: the board keeps its own display options per screen, so a Dashboard does the same.

## Consequences

- This departs from parity on purpose. The phone has no Projects table (with its health, lead and priority columns), no separate Roadmap page, and no drag between Roadmap lanes. Its Dashboard rows drop the team and project columns, and Dashboards can't be created or deleted there.
- Rust returns screen-ready data for each of these (ADR 0013), from code that moves into the shared core (ADR 0017):
  - the evaluated Dashboard (`dashboard_eval`), grouped and filtered;
  - the project's burndown series (`progress_chart`), plus the Progress card's numbers;
  - the team's projects, sectioned by Roadmap commitment.
- Writes to Dashboard groups, Sources, the Dashboard's name and the Home page all go through the shared sync queue. Desktop already pushes these (`sync/push/dashboard.rs`, `sync/push/home_page.rs`), so the phone needs no new Rails work for them.
- What the phone remembers per Dashboard needs local storage. It shares a home with the board's display options: the Android range of the migration sequence, or Kotlin preferences.
