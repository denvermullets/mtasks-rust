//! Migrations for tables the shared core (pull and push) needs. Owned by the
//! future `jait-data` crate. New shared versions take 57..=999 (ADR 0017).

use super::Migration;

pub const SHARED: &[Migration] = &[
    Migration {
        version: 1,
        name: "initial_baseline",
        up: "
            CREATE TABLE IF NOT EXISTS teams (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                identifier TEXT NOT NULL,
                remote_id INTEGER,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS lanes (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                color TEXT,
                position INTEGER NOT NULL,
                team_id TEXT NOT NULL REFERENCES teams(id),
                remote_id INTEGER,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS issues (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                description TEXT,
                priority INTEGER NOT NULL DEFAULT 4,
                team_number INTEGER,
                due_date TEXT,
                estimate REAL,
                started_at TEXT,
                completed_at TEXT,
                canceled_at TEXT,
                lane_id TEXT NOT NULL REFERENCES lanes(id),
                team_id TEXT NOT NULL REFERENCES teams(id),
                remote_id INTEGER,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS sync_queue (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                entity_type TEXT NOT NULL,
                entity_id TEXT NOT NULL,
                action TEXT NOT NULL,
                payload TEXT,
                created_at TEXT NOT NULL,
                synced_at TEXT
            );
        ",
    },
    Migration {
        version: 2,
        name: "expand_teams",
        up: "
            ALTER TABLE teams ADD COLUMN description TEXT;
            ALTER TABLE teams ADD COLUMN archived_at TEXT;
            ALTER TABLE teams ADD COLUMN issue_counter INTEGER NOT NULL DEFAULT 0;
        ",
    },
    Migration {
        version: 3,
        name: "create_projects",
        up: "
            CREATE TABLE IF NOT EXISTS projects (
                id TEXT PRIMARY KEY,
                remote_id INTEGER UNIQUE,
                team_id TEXT NOT NULL REFERENCES teams(id),
                name TEXT NOT NULL,
                description TEXT,
                status TEXT NOT NULL DEFAULT 'backlog',
                priority INTEGER NOT NULL DEFAULT 4,
                lead_id TEXT REFERENCES members(id),
                start_date TEXT,
                due_date TEXT,
                roadmap_commitment TEXT,
                velocity_score INTEGER NOT NULL DEFAULT 0,
                completed_issues_count INTEGER NOT NULL DEFAULT 0,
                total_issues_count INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_projects_team_id ON projects(team_id);
            CREATE INDEX IF NOT EXISTS idx_projects_lead_id ON projects(lead_id);
            CREATE INDEX IF NOT EXISTS idx_projects_team_id_roadmap_commitment
                ON projects(team_id, roadmap_commitment);
        ",
    },
    Migration {
        version: 4,
        name: "create_labels",
        up: "
            CREATE TABLE IF NOT EXISTS labels (
                id TEXT PRIMARY KEY,
                remote_id INTEGER UNIQUE,
                team_id TEXT NOT NULL REFERENCES teams(id),
                name TEXT NOT NULL,
                color TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                UNIQUE(team_id, name)
            );
            CREATE INDEX IF NOT EXISTS idx_labels_team_id ON labels(team_id);

            CREATE TABLE IF NOT EXISTS issue_labels (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                issue_id TEXT NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
                label_id TEXT NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                UNIQUE(issue_id, label_id)
            );
            CREATE INDEX IF NOT EXISTS idx_issue_labels_issue_id ON issue_labels(issue_id);
            CREATE INDEX IF NOT EXISTS idx_issue_labels_label_id ON issue_labels(label_id);

            CREATE TABLE IF NOT EXISTS project_labels (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                label_id TEXT NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                UNIQUE(project_id, label_id)
            );
            CREATE INDEX IF NOT EXISTS idx_project_labels_project_id ON project_labels(project_id);
            CREATE INDEX IF NOT EXISTS idx_project_labels_label_id ON project_labels(label_id);
        ",
    },
    Migration {
        version: 5,
        name: "create_members",
        up: "
            CREATE TABLE IF NOT EXISTS members (
                id TEXT PRIMARY KEY,
                remote_id INTEGER UNIQUE,
                team_id TEXT NOT NULL REFERENCES teams(id),
                name TEXT NOT NULL,
                email TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                UNIQUE(team_id, email)
            );
            CREATE INDEX IF NOT EXISTS idx_members_team_id ON members(team_id);
        ",
    },
    Migration {
        version: 6,
        name: "expand_issues",
        up: "
            ALTER TABLE issues ADD COLUMN project_id TEXT REFERENCES projects(id);
            ALTER TABLE issues ADD COLUMN parent_issue_id TEXT REFERENCES issues(id);
            ALTER TABLE issues ADD COLUMN assignee_id TEXT REFERENCES members(id);
            ALTER TABLE issues ADD COLUMN creator_id TEXT REFERENCES members(id);
            ALTER TABLE issues ADD COLUMN archived_at TEXT;

            CREATE INDEX IF NOT EXISTS idx_issues_project_id ON issues(project_id);
            CREATE INDEX IF NOT EXISTS idx_issues_parent_issue_id ON issues(parent_issue_id);
            CREATE INDEX IF NOT EXISTS idx_issues_assignee_id ON issues(assignee_id);
            CREATE INDEX IF NOT EXISTS idx_issues_creator_id ON issues(creator_id);
        ",
    },
    Migration {
        version: 7,
        name: "create_issue_dependencies",
        up: "
            CREATE TABLE IF NOT EXISTS issue_dependencies (
                id TEXT PRIMARY KEY,
                remote_id INTEGER UNIQUE,
                blocking_issue_id TEXT NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
                blocked_issue_id TEXT NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                UNIQUE(blocking_issue_id, blocked_issue_id)
            );
            CREATE INDEX IF NOT EXISTS idx_issue_dependencies_blocking
                ON issue_dependencies(blocking_issue_id);
            CREATE INDEX IF NOT EXISTS idx_issue_dependencies_blocked
                ON issue_dependencies(blocked_issue_id);
        ",
    },
    Migration {
        version: 8,
        name: "create_comments",
        up: "
            CREATE TABLE IF NOT EXISTS comments (
                id TEXT PRIMARY KEY,
                remote_id INTEGER UNIQUE,
                issue_id TEXT NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
                author_id TEXT REFERENCES members(id),
                body TEXT NOT NULL,
                parent_id TEXT REFERENCES comments(id),
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_comments_issue_id ON comments(issue_id);
        ",
    },
    Migration {
        version: 9,
        name: "project_progress_health",
        up: "
            ALTER TABLE projects ADD COLUMN progress_percentage INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE projects ADD COLUMN behind_schedule INTEGER NOT NULL DEFAULT 0;
        ",
    },
    Migration {
        version: 10,
        name: "create_issue_events",
        up: "
            CREATE TABLE IF NOT EXISTS issue_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                issue_id TEXT NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
                actor_id TEXT REFERENCES members(id) ON DELETE SET NULL,
                source TEXT NOT NULL DEFAULT 'local',
                kind TEXT NOT NULL,
                old_value TEXT,
                new_value TEXT,
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_issue_events_issue_id
                ON issue_events(issue_id, created_at);
            -- Backfill a 'created' entry for issues that already exist.
            INSERT INTO issue_events (issue_id, actor_id, source, kind, created_at)
                SELECT id, creator_id,
                       CASE WHEN remote_id IS NOT NULL THEN 'sync' ELSE 'local' END,
                       'created', created_at
                FROM issues;
        ",
    },
    Migration {
        version: 11,
        name: "issue_events_refs",
        up: "
            -- Ids behind old_value/new_value so names re-resolve at render time.
            ALTER TABLE issue_events ADD COLUMN old_ref TEXT;
            ALTER TABLE issue_events ADD COLUMN new_ref TEXT;
        ",
    },
    Migration {
        version: 12,
        name: "lane_category",
        up: "
            -- Rails workflow category: backlog, unstarted, started, completed, canceled.
            ALTER TABLE lanes ADD COLUMN category TEXT;
        ",
    },
    Migration {
        version: 13,
        name: "issues_deleted_at",
        up: "
            -- Local tombstone: a deleted issue keeps its row (hidden everywhere)
            -- so a later pull can't resurrect it from the server.
            ALTER TABLE issues ADD COLUMN deleted_at TEXT;
        ",
    },
    Migration {
        version: 14,
        name: "list_etags",
        up: "
            -- Last ETag seen per (team, list) so unchanged lists return 304.
            CREATE TABLE IF NOT EXISTS list_etags (
                team_id TEXT NOT NULL,
                list TEXT NOT NULL,
                etag TEXT NOT NULL,
                PRIMARY KEY (team_id, list)
            );
        ",
    },
    Migration {
        version: 15,
        name: "projects_status_nullable",
        // SQLite cannot drop NOT NULL in place, so rebuild the table. Runs with
        // foreign keys off (see FK_OFF_MIGRATIONS) so the DROP doesn't cascade
        // into project_labels.
        up: "
            CREATE TABLE projects_new (
                id TEXT PRIMARY KEY,
                remote_id INTEGER UNIQUE,
                team_id TEXT NOT NULL REFERENCES teams(id),
                name TEXT NOT NULL,
                description TEXT,
                status TEXT,
                priority INTEGER NOT NULL DEFAULT 4,
                lead_id TEXT REFERENCES members(id),
                start_date TEXT,
                due_date TEXT,
                roadmap_commitment TEXT,
                velocity_score INTEGER NOT NULL DEFAULT 0,
                completed_issues_count INTEGER NOT NULL DEFAULT 0,
                total_issues_count INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                progress_percentage INTEGER NOT NULL DEFAULT 0,
                behind_schedule INTEGER NOT NULL DEFAULT 0
            );
            INSERT INTO projects_new
                (id, remote_id, team_id, name, description, status, priority, lead_id,
                 start_date, due_date, roadmap_commitment, velocity_score,
                 completed_issues_count, total_issues_count, created_at, updated_at,
                 progress_percentage, behind_schedule)
                SELECT id, remote_id, team_id, name, description, status, priority, lead_id,
                       start_date, due_date, roadmap_commitment, velocity_score,
                       completed_issues_count, total_issues_count, created_at, updated_at,
                       progress_percentage, behind_schedule
                FROM projects;
            DROP TABLE projects;
            ALTER TABLE projects_new RENAME TO projects;
            CREATE INDEX IF NOT EXISTS idx_projects_team_id ON projects(team_id);
            CREATE INDEX IF NOT EXISTS idx_projects_lead_id ON projects(lead_id);
            CREATE INDEX IF NOT EXISTS idx_projects_team_id_roadmap_commitment
                ON projects(team_id, roadmap_commitment);
        ",
    },
    Migration {
        version: 16,
        name: "issue_dependencies_kind_direction",
        up: "
            -- kind mirrors Rails (blocks | relates | duplicates). direction is
            -- stored relative to blocking_issue_id (the link's source side):
            -- blocking | relates | duplicates.
            ALTER TABLE issue_dependencies ADD COLUMN kind TEXT NOT NULL DEFAULT 'blocks';
            ALTER TABLE issue_dependencies ADD COLUMN direction TEXT NOT NULL DEFAULT 'blocking';
        ",
    },
    Migration {
        version: 17,
        name: "team_access_lost",
        up: "
            -- Set when Rails answered a push with a team-access 404 (team archived
            -- or dropped from the token). Cleared when a pull sees the team again.
            ALTER TABLE teams ADD COLUMN access_lost_at TEXT;
        ",
    },
    Migration {
        version: 18,
        name: "sync_queue_attempted_at",
        up: "
            -- When a create's POST was first attempted (set before sending), so a
            -- retry can look for the record the earlier attempt may have made.
            ALTER TABLE sync_queue ADD COLUMN attempted_at TEXT;
        ",
    },
    Migration {
        version: 19,
        name: "pull_cursors",
        up: "
            -- Incremental-pull cursor per (team, resource): the X-Server-Time of
            -- the last fully applied pull. resource: issues | (later) comments,
            -- projects, tombstones, ...
            CREATE TABLE IF NOT EXISTS pull_cursors (
                team_id TEXT NOT NULL,
                resource TEXT NOT NULL,
                cursor TEXT NOT NULL,
                PRIMARY KEY (team_id, resource)
            );
        ",
    },
    Migration {
        version: 20,
        name: "comments_owner",
        // A comment belongs to an issue or a project (exactly one), so issue_id
        // becomes nullable: rebuild the table. Runs with foreign keys off (see
        // FK_OFF_MIGRATIONS) so the DROP doesn't trip the parent_id self-reference.
        up: "
            CREATE TABLE comments_new (
                id TEXT PRIMARY KEY,
                remote_id INTEGER UNIQUE,
                issue_id TEXT REFERENCES issues(id) ON DELETE CASCADE,
                project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
                author_id TEXT REFERENCES members(id),
                body TEXT NOT NULL,
                parent_id TEXT REFERENCES comments(id),
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                CHECK ((issue_id IS NULL) != (project_id IS NULL))
            );
            INSERT INTO comments_new
                (id, remote_id, issue_id, author_id, body, parent_id, created_at, updated_at)
                SELECT id, remote_id, issue_id, author_id, body, parent_id, created_at, updated_at
                FROM comments;
            DROP TABLE comments;
            ALTER TABLE comments_new RENAME TO comments;
            CREATE INDEX IF NOT EXISTS idx_comments_issue_id ON comments(issue_id);
            CREATE INDEX IF NOT EXISTS idx_comments_project_id ON comments(project_id);
        ",
    },
    Migration {
        version: 21,
        name: "notifications",
        up: "
            -- Local mirror of the user's Notifications (not team-scoped). Rows
            -- are keyed locally by a uuid and matched to the server by remote_id.
            CREATE TABLE IF NOT EXISTS notifications (
                id TEXT PRIMARY KEY,
                remote_id INTEGER NOT NULL UNIQUE,
                action TEXT NOT NULL,
                message TEXT NOT NULL,
                actor_name TEXT,
                issue_remote_id INTEGER,
                issue_identifier TEXT,
                issue_title TEXT,
                team_remote_id INTEGER,
                comment_remote_id INTEGER,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                read_at TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_notifications_read_created
                ON notifications (read_at, created_at);
        ",
    },
    Migration {
        version: 22,
        name: "saved_views",
        up: "
            -- Local mirror of the user's Saved views. `query` is the raw Rails
            -- string->string map as JSON, with remote ids, unknown keys kept.
            CREATE TABLE IF NOT EXISTS saved_views (
                id TEXT PRIMARY KEY,
                remote_id INTEGER UNIQUE,
                team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                query TEXT NOT NULL DEFAULT '{}',
                position INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_saved_views_team_position
                ON saved_views (team_id, position);
        ",
    },
    Migration {
        version: 23,
        name: "home_page_table",
        up: "
            -- The user's Home page: a single row (id = 1). `local_view_id` is
            -- set instead of a remote id for a Saved view not pushed yet.
            CREATE TABLE IF NOT EXISTS home_page (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                kind TEXT NOT NULL,
                remote_id INTEGER NOT NULL DEFAULT 0,
                local_view_id TEXT
            );
            -- Move the value older builds kept in pull_cursors as 'kind:id'
            -- (or 'kind:~local-uuid'), then drop that row.
            INSERT OR IGNORE INTO home_page (id, kind, remote_id, local_view_id)
                SELECT 1,
                    substr(cursor, 1, instr(cursor, ':') - 1),
                    CASE WHEN substr(cursor, instr(cursor, ':') + 1, 1) = '~' THEN 0
                         ELSE CAST(substr(cursor, instr(cursor, ':') + 1) AS INTEGER) END,
                    CASE WHEN substr(cursor, instr(cursor, ':') + 1, 1) = '~'
                         THEN substr(cursor, instr(cursor, ':') + 2) END
                FROM pull_cursors
                WHERE team_id = 'user' AND resource = 'home_page' AND instr(cursor, ':') > 0;
            DELETE FROM pull_cursors WHERE team_id = 'user' AND resource = 'home_page';
        ",
    },
    Migration {
        version: 24,
        name: "issue_activity_entries",
        up: "
            -- Cached server Activity entries for an issue. `entry_cursor` is
            -- '<type>:<id>': server ids collide across entry types, so never
            -- key on the bare id. `payload` is the structured JSON; `description`
            -- is the server's text fallback.
            CREATE TABLE IF NOT EXISTS issue_activity_entries (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                issue_id TEXT NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
                entry_cursor TEXT NOT NULL,
                entry_type TEXT NOT NULL,
                created_at TEXT NOT NULL,
                actor_remote_id INTEGER,
                actor_name TEXT,
                payload TEXT NOT NULL DEFAULT '{}',
                description TEXT NOT NULL DEFAULT '',
                UNIQUE (issue_id, entry_cursor)
            );
            CREATE INDEX IF NOT EXISTS idx_issue_activity_entries_issue_created
                ON issue_activity_entries (issue_id, created_at);
        ",
    },
    Migration {
        version: 25,
        name: "issue_activity_state",
        up: "
            -- Per-issue Activity fetch state: the cursor (X-Server-Time of the
            -- last successful fetch) and whether the full history is fetched.
            CREATE TABLE IF NOT EXISTS issue_activity_state (
                issue_id TEXT PRIMARY KEY REFERENCES issues(id) ON DELETE CASCADE,
                cursor TEXT,
                fully_fetched INTEGER NOT NULL DEFAULT 0
            );
        ",
    },
    Migration {
        version: 26,
        name: "issue_events_sync_queue_link",
        up: "
            -- Link a local Activity row (a Pending change) to the sync_queue
            -- entry that will push it. NULL for existing rows.
            ALTER TABLE issue_events ADD COLUMN sync_queue_id INTEGER;
        ",
    },
    Migration {
        version: 27,
        name: "activity_upgrade_clear_guessed_events",
        up: "
            -- Activity now comes from the server. Drop every guessed row
            -- (sync-derived rows, backfilled/created rows) except local edits
            -- that still have an unsynced queue entry: those become Pending
            -- changes. Field edits match an unsynced `issue` entry for their
            -- issue; dependency edits (blocking / blocked_by) match an unsynced
            -- `dependency` entry for their edge (a create via the edge row, a
            -- delete via the blocking issue's remote id in the payload, since
            -- the edge row is gone). Link rule: the EARLIEST matching entry
            -- whose created_at >= the event's created_at, else the latest.
            CREATE TEMP TABLE m27_candidates AS
            SELECT e.id AS event_id, q.id AS queue_id,
                   q.created_at AS queue_at, e.created_at AS event_at
              FROM issue_events e
              JOIN sync_queue q ON q.synced_at IS NULL AND (
                   (e.kind NOT IN ('blocking', 'blocked_by')
                    AND q.entity_type = 'issue' AND q.entity_id = e.issue_id)
                OR (e.kind IN ('blocking', 'blocked_by')
                    AND q.entity_type = 'dependency'
                    AND ((e.new_ref IS NOT NULL AND q.action = 'create'
                          AND EXISTS (
                              SELECT 1 FROM issue_dependencies d
                               WHERE d.id = q.entity_id
                                 AND d.blocking_issue_id = CASE e.kind
                                     WHEN 'blocking' THEN e.issue_id ELSE e.new_ref END
                                 AND d.blocked_issue_id = CASE e.kind
                                     WHEN 'blocking' THEN e.new_ref ELSE e.issue_id END))
                      OR (e.old_ref IS NOT NULL AND q.action = 'delete'
                          AND json_extract(q.payload, '$.issue_remote_id') = (
                              SELECT i.remote_id FROM issues i
                               WHERE i.id = CASE e.kind
                                     WHEN 'blocking' THEN e.issue_id ELSE e.old_ref END)))))
             WHERE e.source = 'local' AND e.kind <> 'created';
            UPDATE issue_events
               SET sync_queue_id = COALESCE(
                   (SELECT c.queue_id FROM m27_candidates c
                     WHERE c.event_id = issue_events.id AND c.queue_at >= c.event_at
                     ORDER BY c.queue_at, c.queue_id LIMIT 1),
                   (SELECT MAX(c.queue_id) FROM m27_candidates c
                     WHERE c.event_id = issue_events.id))
             WHERE source = 'local' AND kind <> 'created';
            DROP TABLE m27_candidates;
            DELETE FROM issue_events
             WHERE kind = 'created'
                OR source <> 'local'
                OR sync_queue_id IS NULL;
        ",
    },
    Migration {
        version: 28,
        name: "recurring_issues",
        up: "
            -- Local mirror of a team's Recurring issues (schedule templates the
            -- server spawns issues from). `time_zone` NULL means the creator's
            -- preference, not yet resolved by the server. Assignee/project/lane
            -- are local refs, nulled when the target goes; `assignee_name` is the
            -- server's name, kept for display. The pull cursor lives in
            -- pull_cursors (resource 'recurring_issues').
            CREATE TABLE IF NOT EXISTS recurring_issues (
                id TEXT PRIMARY KEY,
                remote_id INTEGER UNIQUE,
                team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
                title TEXT NOT NULL,
                description TEXT,
                priority INTEGER NOT NULL DEFAULT 4,
                frequency TEXT NOT NULL,
                interval INTEGER NOT NULL DEFAULT 1,
                weekday INTEGER,
                day_of_month INTEGER,
                time_zone TEXT,
                active INTEGER NOT NULL DEFAULT 1,
                next_run_on TEXT,
                last_run_at TEXT,
                assignee_id TEXT REFERENCES members(id) ON DELETE SET NULL,
                assignee_name TEXT,
                project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
                lane_id TEXT REFERENCES lanes(id) ON DELETE SET NULL,
                creator_remote_id INTEGER,
                creator_name TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_recurring_issues_team_id
                ON recurring_issues (team_id);

            CREATE TABLE IF NOT EXISTS recurring_issue_labels (
                recurring_issue_id TEXT NOT NULL REFERENCES recurring_issues(id) ON DELETE CASCADE,
                label_id TEXT NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
                PRIMARY KEY (recurring_issue_id, label_id)
            );
            CREATE INDEX IF NOT EXISTS idx_recurring_issue_labels_label_id
                ON recurring_issue_labels (label_id);
        ",
    },
    Migration {
        version: 29,
        name: "issue_recurring_issue_id",
        up: "
            -- Which recurring issue spawned an issue (local ref; NULL for
            -- hand-made issues, and when the recurring issue is deleted,
            -- matching the server's on_delete: :nullify).
            ALTER TABLE issues ADD COLUMN recurring_issue_id TEXT
                REFERENCES recurring_issues(id) ON DELETE SET NULL;
            CREATE INDEX IF NOT EXISTS idx_issues_recurring_issue_id
                ON issues (recurring_issue_id);
        ",
    },
    Migration {
        version: 30,
        name: "attachments",
        up: "
            -- Files attached to an issue, project or comment. `owner_id` is
            -- the owner's LOCAL id (polymorphic, so no FK). Synced rows are
            -- replaced from each pull of the owner's `files`; pending and
            -- failed rows are local-only and survive the replace.
            CREATE TABLE IF NOT EXISTS attachments (
                id TEXT PRIMARY KEY,
                remote_id INTEGER,
                owner_kind TEXT NOT NULL
                    CHECK (owner_kind IN ('issue', 'project', 'comment')),
                owner_id TEXT NOT NULL,
                blob_id INTEGER,
                filename TEXT NOT NULL,
                content_type TEXT NOT NULL DEFAULT '',
                byte_size INTEGER NOT NULL DEFAULT 0,
                checksum TEXT,
                created_at TEXT NOT NULL,
                upload_state TEXT NOT NULL DEFAULT 'synced'
                    CHECK (upload_state IN ('synced', 'pending', 'failed')),
                failure_reason TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_attachments_owner
                ON attachments (owner_kind, owner_id);
            CREATE UNIQUE INDEX IF NOT EXISTS idx_attachments_remote_id
                ON attachments (remote_id) WHERE remote_id IS NOT NULL;
        ",
    },
    Migration {
        version: 31,
        name: "file_cache",
        up: "
            -- Index of downloaded blobs in the local file cache (see
            -- src/files/cache.rs). Local only, never synced.
            CREATE TABLE IF NOT EXISTS file_cache (
                blob_key TEXT PRIMARY KEY,
                path TEXT NOT NULL,
                byte_size INTEGER NOT NULL,
                last_accessed TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_file_cache_last_accessed
                ON file_cache (last_accessed);
        ",
    },
    Migration {
        version: 32,
        name: "attachments_pending_upload",
        up: "
            -- Pending-upload state lives on the attachment row itself (only
            -- meaningful while upload_state is 'pending' or 'failed').
            -- outbox_path: the staged copy of the bytes. upload_kind:
            -- 'attachment' (listed on the owner) or 'inline_image' (a bare
            -- blob referenced from a body). placeholder_uuid: the token an
            -- inline image's `jait-pending://<uuid>` URL carries.
            -- signed_id / blob_filename: set once the direct upload (and its
            -- PUT) completed; the attach / body rewrite uses them.
            ALTER TABLE attachments ADD COLUMN outbox_path TEXT;
            ALTER TABLE attachments ADD COLUMN upload_kind TEXT NOT NULL DEFAULT 'attachment'
                CHECK (upload_kind IN ('attachment', 'inline_image'));
            ALTER TABLE attachments ADD COLUMN placeholder_uuid TEXT;
            ALTER TABLE attachments ADD COLUMN signed_id TEXT;
            ALTER TABLE attachments ADD COLUMN blob_filename TEXT;
        ",
    },
    Migration {
        version: 33,
        name: "dashboards",
        up: "
            -- Local mirror of the user's Dashboards (config only; issues are
            -- evaluated locally). Group sources hold the source's REMOTE id.
            CREATE TABLE IF NOT EXISTS dashboards (
                id TEXT PRIMARY KEY,
                remote_id INTEGER UNIQUE,
                name TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                position INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS dashboard_groups (
                id TEXT PRIMARY KEY,
                remote_id INTEGER UNIQUE,
                dashboard_id TEXT NOT NULL REFERENCES dashboards(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                color TEXT NOT NULL DEFAULT '#6366f1',
                position INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_dashboard_groups_dashboard_position
                ON dashboard_groups (dashboard_id, position);
            CREATE TABLE IF NOT EXISTS dashboard_group_sources (
                group_id TEXT NOT NULL REFERENCES dashboard_groups(id) ON DELETE CASCADE,
                source_type TEXT NOT NULL CHECK (source_type IN ('team', 'project', 'label')),
                source_remote_id INTEGER NOT NULL,
                include_all INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (group_id, source_type, source_remote_id)
            );
        ",
    },
    Migration {
        version: 34,
        name: "remove_issue_archiving",
        up: "
            -- Rails has no issue archive action, so issues no longer have an
            -- archive state. Archived rows are deleted with everything attached,
            -- and their pending sync entries are retired.
            DELETE FROM issue_events WHERE sync_queue_id IN (
                SELECT id FROM sync_queue WHERE synced_at IS NULL AND (
                    (entity_type = 'issue' AND entity_id IN
                        (SELECT id FROM issues WHERE archived_at IS NOT NULL))
                    OR (entity_type = 'comment' AND entity_id IN
                        (SELECT id FROM comments WHERE issue_id IN
                            (SELECT id FROM issues WHERE archived_at IS NOT NULL)))));
            UPDATE sync_queue SET synced_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
             WHERE synced_at IS NULL AND (
                (entity_type = 'issue' AND entity_id IN
                    (SELECT id FROM issues WHERE archived_at IS NOT NULL))
                OR (entity_type = 'comment' AND entity_id IN
                    (SELECT id FROM comments WHERE issue_id IN
                        (SELECT id FROM issues WHERE archived_at IS NOT NULL))));
            DELETE FROM attachments WHERE
                (owner_kind = 'issue' AND owner_id IN
                    (SELECT id FROM issues WHERE archived_at IS NOT NULL))
                OR (owner_kind = 'comment' AND owner_id IN
                    (SELECT id FROM comments WHERE issue_id IN
                        (SELECT id FROM issues WHERE archived_at IS NOT NULL)));
            DELETE FROM notifications WHERE issue_remote_id IN
                (SELECT remote_id FROM issues
                  WHERE archived_at IS NOT NULL AND remote_id IS NOT NULL);
            UPDATE issues SET parent_issue_id = NULL WHERE parent_issue_id IN
                (SELECT id FROM issues WHERE archived_at IS NOT NULL);
            DELETE FROM comments WHERE issue_id IN
                (SELECT id FROM issues WHERE archived_at IS NOT NULL);
            DELETE FROM issue_labels WHERE issue_id IN
                (SELECT id FROM issues WHERE archived_at IS NOT NULL);
            DELETE FROM issue_dependencies WHERE
                blocking_issue_id IN (SELECT id FROM issues WHERE archived_at IS NOT NULL)
                OR blocked_issue_id IN (SELECT id FROM issues WHERE archived_at IS NOT NULL);
            DELETE FROM issue_events WHERE issue_id IN
                (SELECT id FROM issues WHERE archived_at IS NOT NULL);
            DELETE FROM issue_activity_entries WHERE issue_id IN
                (SELECT id FROM issues WHERE archived_at IS NOT NULL);
            DELETE FROM issue_activity_state WHERE issue_id IN
                (SELECT id FROM issues WHERE archived_at IS NOT NULL);
            DELETE FROM issues WHERE archived_at IS NOT NULL;
            ALTER TABLE issues DROP COLUMN archived_at;
            -- The next pull lists each team in full, so a deleted row the server
            -- still has comes back. Incremental pulls wouldn't return it.
            DELETE FROM pull_cursors WHERE resource = 'issues';
        ",
    },
    Migration {
        version: 35,
        name: "issues_team_deleted_index",
        up: "
            -- Cross-team pages (My Issues, dashboards) and Tab switches load
            -- every active team's live issues; see ADR 0001.
            CREATE INDEX IF NOT EXISTS idx_issues_team_deleted
                ON issues(team_id, deleted_at);
            ANALYZE;
        ",
    },
    Migration {
        version: 42,
        name: "sidebar_layout",
        up: "
            -- The user's sidebar groups and team order as last reported by
            -- GET /me, kept so launch can lay out the sidebar offline. Team ids
            -- are remote ids and need not be mirrored locally. Replaced
            -- wholesale on each pull; local only otherwise.
            CREATE TABLE sidebar_groups (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                position INTEGER NOT NULL,
                collapsed INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE sidebar_group_teams (
                group_id TEXT NOT NULL REFERENCES sidebar_groups(id) ON DELETE CASCADE,
                position INTEGER NOT NULL,
                team_remote_id INTEGER NOT NULL,
                PRIMARY KEY (group_id, position)
            );
            CREATE TABLE sidebar_team_order (
                scope TEXT NOT NULL CHECK (scope IN ('owned', 'joined')),
                position INTEGER NOT NULL,
                team_remote_id INTEGER NOT NULL,
                PRIMARY KEY (scope, position)
            );
            -- One row once a pull has reported a sidebar (even an empty one);
            -- no row means the server never did, so the sidebar stays as before.
            CREATE TABLE sidebar_layout_state (
                id INTEGER PRIMARY KEY CHECK (id = 1)
            );
        ",
    },
    Migration {
        version: 43,
        name: "teams_role",
        up: "
            -- 43, not 41: feat/project-terminals already uses 41
            -- (project_terminals), and dev DBs that ran it skipped this.
            -- The signed-in user's role on the team from GET /teams: owner,
            -- admin or member. NULL until a pull carries it (read as member).
            ALTER TABLE teams ADD COLUMN role TEXT;
        ",
    },
    Migration {
        version: 44,
        name: "team_memberships",
        up: "
            -- A member row is one Rails user (`members.remote_id` is the user
            -- id, unique), but a user can be on many teams. Before this, the
            -- row's single team_id was whichever team pulled it last, so
            -- everyone on more than one team vanished from the others (shown
            -- as Unknown on comments, missing from pickers). Membership now
            -- lives here; members.team_id is just the team that first stored
            -- the row.
            CREATE TABLE team_memberships (
                team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
                member_id TEXT NOT NULL REFERENCES members(id) ON DELETE CASCADE,
                PRIMARY KEY (team_id, member_id)
            );
            CREATE INDEX idx_team_memberships_member ON team_memberships(member_id);
            INSERT OR IGNORE INTO team_memberships (team_id, member_id)
                SELECT team_id, id FROM members;
            -- A newly stored member belongs to the team it was stored for.
            -- Insert only: a later team_id rewrite (upsert, purge re-home)
            -- must not grant a membership Rails didn't report.
            CREATE TRIGGER members_insert_membership AFTER INSERT ON members
            BEGIN
                INSERT OR IGNORE INTO team_memberships (team_id, member_id)
                VALUES (NEW.team_id, NEW.id);
            END;
            -- Refetch every team's member list so the memberships lost to
            -- the old single team_id come back on the next sync.
            DELETE FROM list_etags WHERE list = 'members';
        ",
    },
    Migration {
        version: 51,
        name: "issues_unresolved_project_and_assignee",
        up: "
            -- Cross-team projects: an issue's project may belong to a team
            -- this install doesn't sync, and its assignee may be a member of
            -- that team only. Pull keeps the remote reference here (with a
            -- label to show) instead of dropping it, and push sends it back,
            -- so an unrelated local edit never clears the server's value.
            ALTER TABLE issues ADD COLUMN ext_project_remote_id INTEGER;
            ALTER TABLE issues ADD COLUMN ext_project_label TEXT;
            ALTER TABLE issues ADD COLUMN ext_assignee_remote_id INTEGER;
            ALTER TABLE issues ADD COLUMN ext_assignee_name TEXT;
            -- A local change of project (or team) replaces the reference.
            CREATE TRIGGER issues_clear_ext_project
            AFTER UPDATE OF project_id, team_id ON issues
            WHEN NEW.project_id IS NOT OLD.project_id OR NEW.team_id IS NOT OLD.team_id
            BEGIN
                UPDATE issues SET ext_project_remote_id = NULL, ext_project_label = NULL
                WHERE id = NEW.id;
            END;
            CREATE TRIGGER issues_clear_ext_assignee
            AFTER UPDATE OF assignee_id, team_id ON issues
            WHEN NEW.assignee_id IS NOT OLD.assignee_id OR NEW.team_id IS NOT OLD.team_id
            BEGIN
                UPDATE issues SET ext_assignee_remote_id = NULL, ext_assignee_name = NULL
                WHERE id = NEW.id;
            END;
        ",
    },
    Migration {
        version: 57,
        name: "project_activity_entries",
        up: "
            -- Cached server Activity entries for a project (JRAN-100), same
            -- shape as issue_activity_entries. `entry_cursor` is 'version:<id>'.
            CREATE TABLE IF NOT EXISTS project_activity_entries (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                entry_cursor TEXT NOT NULL,
                created_at TEXT NOT NULL,
                actor_remote_id INTEGER,
                actor_name TEXT,
                payload TEXT NOT NULL DEFAULT '{}',
                description TEXT NOT NULL DEFAULT '',
                UNIQUE (project_id, entry_cursor)
            );
            CREATE INDEX IF NOT EXISTS idx_project_activity_entries_project_created
                ON project_activity_entries (project_id, created_at);
        ",
    },
];
