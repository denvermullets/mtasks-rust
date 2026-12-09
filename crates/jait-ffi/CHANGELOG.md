# jait-ffi release notes

Core releases are git tags named `core-vX.Y.Z` (ADR 0017); the crate version matches the tag. The desktop app's user-facing notes stay in the repo-root CHANGELOG.md.

## Unreleased

- Project page (JRAN-95): `project(projectId)` returns `ProjectScreen?`: title, Markdown description, fields (status, priority, lead, start and target dates, Roadmap commitment), `openIssues`/`totalIssues` ("N open of M"), `progress` (`ProgressNumbers`: done, scope, percent, `daysLeft` negative once past the target, `daysLabel`, `behind`), `series` (desktop's `progress_chart` series, at most 60 days) and `weekly` (the Burndown table: every 7 days from the first day plus the last), each a `BurndownPoint` (date, label, scope, started, completed, expected). Re-run on Project, Issue, Lane or Member change events.
- Editor suggestions (JRAN-61): `suggestMembers(teamId, query)` for `@` and `suggestIssues(teamId, excludeIssueId, query)` for `#`, returning `EditorSuggestion { label, detail, insert }` (at most six). Matching, order and insert text are desktop's (`jait_core::mentions`): members by name substring in name order, inserted as `@Name `; issues by exact number, `KEY-n` or title substring, newest first, inserted as `KEY-n `.
- Quick lookups for the Reference preview (JRAN-65): `issueSummary(key)` (key, title, Lane name and colour, assignee name, priority label, local id) and `memberSummary(handle)` (id, name, handle). Case-insensitive; a leading `#` or `@` is fine; an unknown key or handle is `null`, not an error. Types `IssueSummary`, `MemberSummary`.
- Notification poll (JRAN-79): `pollNotifications()` fetches the feed and returns `NotificationPoll.Polled(raise, clear)`, `Failed(message)` or `SignedOut`. `raise` (oldest first) lists `NoticeToRaise` for unread Notifications newer than the last one raised, built from the local mirror (issue key, title, actor, action, headline); `tag` is the stable Android notification tag, and `replaces` is true when an updated rollup supersedes an earlier notice. `clear` lists tags raised earlier whose Notification is now read. The core records what it raised (Android migration 2001), so a repeat poll returns nothing. The first poll on a fresh database only sets the baseline and raises nothing. A failed fetch is `Failed`, so the app can show "New activity in Inbox". Blocking: call off the main thread; needs credentials, not `startSync`.
- Create and delete issues (JRAN-70): `createIssue(NewIssue)` returns `CreateOutcome.Created(issueId)` or `Refused(reason)` (blank title, unknown or archived team, no lanes, unknown parent); optional lane (default: first by position), priority, assignee, project, labels, estimate, due date, body and parent. The issue is on its board at once with `BoardCard.key == null` (show `teamKey` as the placeholder) and `issue().key` the bare team key; when Rails accepts it the real key ("COR-4") arrives with an `Issue` change event. `deleteIssue(issueId)` returns `Deleted` or `NotFound`; the issue leaves every query at once and the delete is pushed (an issue Rails never saw just disappears). Both fire `Issue` for the issue and its parent. `EntityKind.Issue` versions now include the team number.
- Project dependency map (JRAN-104): `projectDependencyMap(projectId, activeOnly)` returns `ProjectDependencyMap?` (`projectName`, `activeOnly`, `ranks`) as `RankSection`s (`rank` from 1, `rows`). Rank 1 holds issues nothing in the project blocks; each later rank sits after everything that blocks it. A `RankRow` after Rank 1 carries `line` "after COR-1, COR-2" with `lineIssueIds`; `outsideProject` names the project of an issue a link pulled in from outside ("No project" if none). `activeOnly` drops completed and canceled issues (desktop's Active / All switch). Ranks are desktop's `dep_graph::project_graph` columns.
- "Move to" (JRAN-46): `moveOptions(issueId, grouping)` returns the `MoveOption`s (key, title, lane icon, `current`) for `MoveGrouping` Lane, Priority, Assignee or Project, from the issue's own team only; keys equal `BoardGroup.key`. `moveIssue(issueId, grouping, targetKey)` writes locally, queues the edit and fires an Issue change event; a key that is not one of the options (another team's lane) returns `MoveOutcome.Refused(reason)` with nothing written.

- Activity (JRAN-63): `activity(issueId, filter)` returns the issue's timeline oldest first as `List<ActivityEntry>` (`ActivityFilter` All, Comments, Changes; `ActivityEntryKind` Comment, Change; each entry has key, actor, at, text, `pending`, commentId, parentId, depth). `addComment(issueId, body)` writes locally, queues for sync and returns the new comment id (null for a blank body or unknown issue, nothing written); it announces `Comment` and `Issue`. An entry is `pending` (the ⏳ badge) until Rails accepts it.
- Dependency map (JRAN-86): `dependencyChain(issueId, depth)` returns `DependencyChain?` for the Dependencies tab: `upstream` levels (farthest first, nearest last), the `focus` row, `related` rows tagged `RelatedKind` (Relates, Duplicates, DuplicatedBy), `downstream` levels (nearest first) and `moreBeyondDepth`. Depth is clamped to 1..5. Each blocker row's `line` is "blocks COR-2" and each blocked row's is "after COR-1", with `lineIssueIds`. Levels are desktop's `dep_graph::issue_graph`.
- Links and Sub-issues (JRAN-90): `addLink(issueId, kind, otherId)` (`LinkKind` BlockedBy, Blocks, RelatesTo, Duplicates), `removeLink(issueId, otherId)`, `addSubIssue(parentId, childId)`, `moveUnder(issueId, newParentId)`, `detach(issueId)`. Each writes locally and queues for sync. A self link, an already linked pair, a blocking loop or an ancestor loop returns `LinkOutcome.Refused(reason)` with nothing written, queued or announced; the checks are desktop's (`jait_core::link_check`, `Hierarchy::validate_parent`).
- `drawerTree()`: the drawer's sidebar groups and sections (groups, Teams you own, Teams you've joined, Archived), each team with its projects, plus Dashboards. Saved views are not included. Types `DrawerTree`, `DrawerSection`, `DrawerSectionKind`, `DrawerTeam`, `DrawerProject`, `DrawerDashboard`.
- `EntityKind` gains `Sidebar` and `Dashboard`. A change to a sidebar group (name, order, teams, collapsed) or to the owned/joined order on a pull fires `Sidebar`. Archiving or un-archiving a team, or a role change, now fires `Team`.
- JRAN-44: `teamBoard(teamId)` returns the team board as `Board?` (groups in lane order with counts, formatted `BoardCard`s; completed issues hidden by default). Evaluation is now `jait_core::display`, shared with the desktop.
- JRAN-77: `inbox(filter)` (Inbox screen query: `InboxScreen { entries, unreadCount }`), `markNotificationRead(id)`, `markAllNotificationsRead()`.
- `issue(issueId)` (JRAN-53): the issue screen query. `IssueScreen` carries key, title, Markdown body, Lane, priority, assignee, labels, estimate, due date, project (each formatted for display), comment count, the latest Activity event and `hasUnsyncedChanges`.
- Session handling (JRAN-124): `signIn(baseUrl, token)` (same user keeps data and replays the queue, a different user or unknown owner is wiped first), `signOut()` (wipes database, queue and files; revocation on the server is the app's job), `unsyncedCount()`, `sessionState()` (`Active` / `SignedOut`) and `setSessionListener`. A 401 on a sync cycle stops sync and keeps data and queue; `startSync` then fails with `CoreException.SignedOut` until `signIn`. New errors `Unauthorized`, `Network`, `SignedOut`. Android migration 2000 (`session_owner`).

## core-v0.1.0

First tag: open the core, sign in, sync, and list teams. Kotlin package `uniffi.jait_ffi`, library `libjait_ffi.so`, UniFFI 0.33.0 (pinned).

### Surface

`JaitCore` (object)
- `JaitCore(dbPath, filesRoot)` throws `CoreException`: opens and migrates the database, builds the runtime.
- `setCredentials(baseUrl, token)`, `settings()`: Rails URL and API token, held in memory only.
- `setChangeListener(listener?)`, `startSync()`, `stopSync()`, `isSyncing()`: background sync with change events.
- `teamList()`: the team list screen query, `List<TeamListItem>`.

Types
- `TeamListItem { id, key, name, role?, archived }`: active teams first, then archived, each by name ignoring case.
- `ChangeListener.onChanges(changes: List<EntityChange>)`, called on the dedicated `jait-events` native thread.
- `EntityChange { kind: EntityKind, ids: List<String> }`; `EntityKind` is Team, Lane, Issue, Project, Label, Member, Comment, Notification.
- `CoreSettings { baseUrl?, token? }`.
- `CoreError` (Kotlin `CoreException`): Storage, InvalidBaseUrl, MissingToken, Setup.

Android only: JNI `dev.jait.core.NativeInit.init(Context)` must run once in `Application.onCreate` before any network I/O (rustls platform verifier).
