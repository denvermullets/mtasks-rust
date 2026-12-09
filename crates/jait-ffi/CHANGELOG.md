# jait-ffi release notes

Core releases are git tags named `core-vX.Y.Z` (ADR 0017); the crate version matches the tag. The desktop app's user-facing notes stay in the repo-root CHANGELOG.md.

## Unreleased

- `drawerTree()`: the drawer's sidebar groups and sections (groups, Teams you own, Teams you've joined, Archived), each team with its projects, plus Dashboards. Saved views are not included. Types `DrawerTree`, `DrawerSection`, `DrawerSectionKind`, `DrawerTeam`, `DrawerProject`, `DrawerDashboard`.
- `EntityKind` gains `Sidebar` and `Dashboard`. A change to a sidebar group (name, order, teams, collapsed) or to the owned/joined order on a pull fires `Sidebar`. Archiving or un-archiving a team, or a role change, now fires `Team`.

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
