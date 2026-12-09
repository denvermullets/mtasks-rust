# jait-ffi release notes

Core releases are git tags named `core-vX.Y.Z` (ADR 0017); the crate version matches the tag. The desktop app's user-facing notes stay in the repo-root CHANGELOG.md.

## Unreleased

- Links and Sub-issues (JRAN-90): `addLink(issueId, kind, otherId)` (`LinkKind` BlockedBy, Blocks, RelatesTo, Duplicates), `removeLink(issueId, otherId)`, `addSubIssue(parentId, childId)`, `moveUnder(issueId, newParentId)`, `detach(issueId)`. Each writes locally and queues for sync. A self link, an already linked pair, a blocking loop or an ancestor loop returns `LinkOutcome.Refused(reason)` with nothing written, queued or announced; the checks are desktop's (`jait_core::link_check`, `Hierarchy::validate_parent`).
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
