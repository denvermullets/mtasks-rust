use rusqlite::{Connection, Result};
use std::collections::HashSet;

struct Migration {
    version: u32,
    name: &'static str,
    up: &'static str,
}

const MIGRATIONS: &[Migration] = &[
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
        version: 36,
        name: "open_tabs",
        up: "
            -- The open Tabs, in order. Local only: never queued for Data sync.
            CREATE TABLE open_tabs (
                position INTEGER PRIMARY KEY,
                kind TEXT NOT NULL,
                ref_id TEXT,
                is_active INTEGER NOT NULL DEFAULT 0
            );
        ",
    },
    Migration {
        version: 37,
        name: "open_tabs_page",
        up: "
            -- The page a Tab returns to on relaunch: NULL is the Tab's root,
            -- else board, projects, roadmap, recurring or view:<saved view id>.
            ALTER TABLE open_tabs ADD COLUMN page TEXT;
        ",
    },
    Migration {
        version: 38,
        name: "team_terminal_dirs",
        up: "
            -- Where a team's new Terminals start. Local only: never queued for
            -- Data sync. Removed with the team.
            CREATE TABLE team_terminal_dirs (
                team_id TEXT PRIMARY KEY REFERENCES teams(id) ON DELETE CASCADE,
                path TEXT NOT NULL
            );
        ",
    },
    Migration {
        version: 39,
        name: "terminal_records",
        up: "
            -- One row per Terminal in a team's strip: its name and working
            -- directory, not its process or scrollback. Local only: never queued
            -- for Data sync. Removed with the team.
            CREATE TABLE terminal_records (
                id TEXT PRIMARY KEY,
                team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                cwd TEXT,
                position INTEGER NOT NULL
            );
            CREATE INDEX idx_terminal_records_team ON terminal_records(team_id, position);
        ",
    },
    Migration {
        version: 40,
        name: "panel_states",
        up: "
            -- A Tab's Terminal panel: visibility, height, layout and which
            -- Terminal fills each pane. `panes` is a JSON array of Terminal
            -- record ids (terminal_records.id), never engine ids. Local only:
            -- never queued for Data sync. tab_kind is a Tab's kind as in
            -- open_tabs, or 'implicit' for the panel state saved before Tabs
            -- had their own.
            CREATE TABLE panel_states (
                tab_kind TEXT NOT NULL,
                tab_ref TEXT NOT NULL DEFAULT '',
                visible INTEGER NOT NULL,
                height REAL,
                layout TEXT NOT NULL,
                panes TEXT NOT NULL,
                focused_pane INTEGER NOT NULL,
                PRIMARY KEY (tab_kind, tab_ref)
            );
        ",
    },
    Migration {
        version: 41,
        name: "project_terminals",
        up: "
            -- A Terminal started on a project belongs to that project (local
            -- id); NULL is a team's own. No foreign key: project rows are
            -- rewritten by Data sync, and a team purge clears these itself.
            ALTER TABLE terminal_records ADD COLUMN project_id TEXT;
            -- Where a project's new Terminals start; unset falls back to the
            -- team's folder. Local only: never queued for Data sync.
            CREATE TABLE project_terminal_dirs (
                project_id TEXT PRIMARY KEY,
                path TEXT NOT NULL
            );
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
        version: 45,
        name: "panel_states_splits",
        up: "
            -- How a Tab's Terminal panes share the panel after a divider
            -- drag: JSON [[column weights], [row weights]]. NULL is even.
            ALTER TABLE panel_states ADD COLUMN splits TEXT;
        ",
    },
    Migration {
        version: 46,
        name: "stable_tab_ids",
        up: "
            -- A Tab has its own id (ADR 0004), so two Tabs can be on the same
            -- page. Existing rows get one each: 32 hex digits, which is a UUID
            -- without hyphens and reads back as one.
            ALTER TABLE open_tabs ADD COLUMN tab_id TEXT;
            UPDATE open_tabs SET tab_id = lower(hex(randomblob(16)));
            CREATE UNIQUE INDEX idx_open_tabs_tab_id ON open_tabs(tab_id);
            -- panel_states follows: one row per Tab id, '' for the implicit
            -- panel saved before Tabs had their own. A panel whose Tab isn't
            -- open is dropped; nothing could read it back.
            CREATE TABLE panel_states_v2 (
                tab_id TEXT PRIMARY KEY,
                visible INTEGER NOT NULL,
                height REAL,
                layout TEXT NOT NULL,
                panes TEXT NOT NULL,
                focused_pane INTEGER NOT NULL,
                splits TEXT
            );
            INSERT OR IGNORE INTO panel_states_v2
                (tab_id, visible, height, layout, panes, focused_pane, splits)
            SELECT o.tab_id, p.visible, p.height, p.layout, p.panes, p.focused_pane, p.splits
            FROM panel_states p
            JOIN open_tabs o ON o.kind = p.tab_kind AND COALESCE(o.ref_id, '') = p.tab_ref;
            INSERT OR IGNORE INTO panel_states_v2
                (tab_id, visible, height, layout, panes, focused_pane, splits)
            SELECT '', visible, height, layout, panes, focused_pane, splits
            FROM panel_states WHERE tab_kind = 'implicit';
            DROP TABLE panel_states;
            ALTER TABLE panel_states_v2 RENAME TO panel_states;
        ",
    },
    Migration {
        version: 47,
        name: "terminal_records_tab",
        up: "
            -- A Terminal belongs to the Tab it was started in (ADR 0004), not to a
            -- team or project. team_id and project_id stay as where it started;
            -- the team foreign key goes, since removing a team no longer removes
            -- its Terminals (their Tab moves to Home and keeps them).
            CREATE TABLE terminal_records_v2 (
                id TEXT PRIMARY KEY,
                team_id TEXT NOT NULL,
                name TEXT NOT NULL,
                cwd TEXT,
                position INTEGER NOT NULL,
                project_id TEXT,
                tab_id TEXT NOT NULL DEFAULT ''
            );
            -- Each record goes to the open Tab for its project, else the open
            -- Tab for its team. A project Tab is a 'project' row until JRST-560
            -- folds that kind away.
            INSERT INTO terminal_records_v2 (id, team_id, name, cwd, position, project_id, tab_id)
            SELECT r.id, r.team_id, r.name, r.cwd, r.position, r.project_id,
                   COALESCE(
                       (SELECT o.tab_id FROM open_tabs o
                         WHERE o.kind = 'project' AND o.ref_id = r.project_id
                         ORDER BY o.position LIMIT 1),
                       (SELECT o.tab_id FROM open_tabs o
                         WHERE o.kind = 'team' AND o.ref_id = r.team_id
                         ORDER BY o.position LIMIT 1),
                       ''
                   )
            FROM terminal_records r;
            -- Any left over get a new Tab opened on their project, else their
            -- team: one per page, at the end of the bar, not active.
            CREATE TEMP TABLE new_terminal_tabs (
                n INTEGER PRIMARY KEY AUTOINCREMENT,
                kind TEXT NOT NULL,
                ref_id TEXT NOT NULL,
                tab_id TEXT NOT NULL
            );
            INSERT INTO new_terminal_tabs (kind, ref_id, tab_id)
            SELECT kind, ref_id, lower(hex(randomblob(16))) FROM (
                SELECT DISTINCT
                       CASE WHEN project_id IS NULL THEN 'team' ELSE 'project' END AS kind,
                       COALESCE(project_id, team_id) AS ref_id
                FROM terminal_records_v2 WHERE tab_id = ''
                ORDER BY 1, 2
            );
            INSERT INTO open_tabs (position, kind, ref_id, is_active, tab_id)
            SELECT (SELECT COALESCE(MAX(position) + 1, 0) FROM open_tabs) + n - 1,
                   kind, ref_id, 0, tab_id
            FROM new_terminal_tabs;
            UPDATE terminal_records_v2 SET tab_id = (
                SELECT n.tab_id FROM new_terminal_tabs n
                WHERE n.kind = CASE WHEN terminal_records_v2.project_id IS NULL THEN 'team' ELSE 'project' END
                  AND n.ref_id = COALESCE(terminal_records_v2.project_id, terminal_records_v2.team_id)
            ) WHERE tab_id = '';
            DROP TABLE new_terminal_tabs;
            DROP TABLE terminal_records;
            ALTER TABLE terminal_records_v2 RENAME TO terminal_records;
            CREATE INDEX idx_terminal_records_tab ON terminal_records(tab_id, position);
        ",
    },
    Migration {
        version: 48,
        name: "panel_states_groups",
        up: "
            -- A Tab's split groups other than the one showing: a JSON array of
            -- {layout, panes, focused_pane, splits}, panes by record key as
            -- in `panes`. NULL is none.
            ALTER TABLE panel_states ADD COLUMN groups TEXT;
        ",
    },
    Migration {
        version: 49,
        name: "panel_states_tree",
        up: "
            -- The showing panel's Pane tree as JSON text (`PaneTree::to_json`).
            -- NULL is a row from before the Pane tree: it is built from the
            -- old layout/panes/splits columns, which stay as they are.
            ALTER TABLE panel_states ADD COLUMN tree TEXT;
        ",
    },
    Migration {
        version: 50,
        name: "panel_states_drop_old_layout_and_sidebar_expanded",
        up: "
            -- JRST-612: 0.20.0 stored Pane trees and converted old rows on
            -- save; that was the one release to read the old Single / Columns
            -- / Grid layout. layout, panes and splits go. A row still without
            -- a tree (skipped 0.20.0) loads as an empty panel.
            CREATE TABLE panel_states_v3 (
                tab_id TEXT PRIMARY KEY,
                visible INTEGER NOT NULL,
                height REAL,
                focused_pane INTEGER NOT NULL,
                groups TEXT,
                tree TEXT
            );
            INSERT INTO panel_states_v3 (tab_id, visible, height, focused_pane, groups, tree)
            SELECT tab_id, visible, height, focused_pane, groups, tree FROM panel_states;
            DROP TABLE panel_states;
            ALTER TABLE panel_states_v3 RENAME TO panel_states;
            -- Which teams the sidebar has expanded, as a JSON array of local
            -- team ids, so a relaunch shows the same ones. No row: never saved.
            CREATE TABLE sidebar_expanded (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                team_ids TEXT NOT NULL
            );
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
        version: 52,
        name: "claude_sessions_and_subagents",
        up: "
            -- Session archive (local to this device, never enqueued to
            -- sync_queue). One row per Claude session; the first prompt is
            -- kept in full. Times are ISO strings.
            CREATE TABLE claude_sessions (
                session_id TEXT PRIMARY KEY,
                cwd TEXT,
                git_branch TEXT,
                title TEXT,
                first_prompt TEXT,
                started_at TEXT,
                ended_at TEXT,
                version TEXT,
                compaction_count INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX idx_claude_sessions_started ON claude_sessions(started_at);
            CREATE TABLE claude_subagents (
                session_id TEXT NOT NULL,
                agent_id TEXT NOT NULL,
                agent_type TEXT,
                description TEXT,
                model TEXT,
                started_at TEXT,
                ended_at TEXT,
                PRIMARY KEY (session_id, agent_id)
            );
        ",
    },
    Migration {
        version: 53,
        name: "claude_token_buckets_and_import_cursors",
        up: "
            -- Session archive, continued (local only, never enqueued to
            -- sync_queue). Hourly token counts per session / Subagent /
            -- model; cost is never stored (computed at read time). agent_id
            -- is '' for the session's own main thread.
            CREATE TABLE claude_token_buckets (
                session_id TEXT NOT NULL,
                agent_id TEXT NOT NULL DEFAULT '',
                model TEXT NOT NULL,
                hour TEXT NOT NULL,
                input_tokens INTEGER NOT NULL DEFAULT 0,
                output_tokens INTEGER NOT NULL DEFAULT 0,
                cache_write_5m_tokens INTEGER NOT NULL DEFAULT 0,
                cache_write_1h_tokens INTEGER NOT NULL DEFAULT 0,
                cache_read_tokens INTEGER NOT NULL DEFAULT 0,
                requests INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (session_id, agent_id, model, hour)
            );
            CREATE INDEX idx_claude_token_buckets_hour ON claude_token_buckets(hour);
            -- How far each source file has been imported.
            CREATE TABLE claude_import_cursors (
                path TEXT PRIMARY KEY,
                byte_offset INTEGER NOT NULL,
                size INTEGER NOT NULL,
                prefix_hash TEXT NOT NULL
            );
        ",
    },
    Migration {
        version: 54,
        name: "claude_archive_meta",
        up: "
            -- Session archive facts that are not per session (local only,
            -- never enqueued to sync_queue). `parser_version`: the transcript
            -- parser the archive was built with; a lower one than the app's
            -- re-imports the files that still exist. Absent means 0.
            CREATE TABLE claude_archive_meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
        ",
    },
    Migration {
        version: 55,
        name: "panel_states_claude",
        up: "
            -- JRST-747: the Tab's Claude panel (open, mode, width) is saved
            -- beside its Pane tree, as JSON. NULL: never saved, so closed.
            -- Claude panes still in a stored tree are folded into it on read.
            ALTER TABLE panel_states ADD COLUMN claude TEXT;
        ",
    },
    Migration {
        version: 56,
        name: "host_import",
        up: "
            -- JRST-818: one row once the Terminal Host confirmed the one-time
            -- import of `terminal_records` (JRST-768). From then on the app
            -- never writes `terminal_records` again (it is dropped a release
            -- later). Local only, never enqueued to sync_queue.
            CREATE TABLE host_import (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                confirmed_at TEXT NOT NULL
            );
        ",
    },
];

/// Migrations that rebuild a table other tables reference. They must run with
/// `PRAGMA foreign_keys=OFF`, which is a no-op inside a transaction, so `run`
/// toggles it around the transaction.
const FK_OFF_MIGRATIONS: &[u32] = &[15, 20];

pub fn run(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at TEXT NOT NULL
        );",
    )?;

    bootstrap_legacy(conn)?;

    let applied: HashSet<u32> = {
        let mut stmt = conn.prepare("SELECT version FROM schema_migrations")?;
        let rows = stmt.query_map([], |row| row.get::<_, i64>(0).map(|v| v as u32))?;
        rows.collect::<Result<_>>()?
    };

    for migration in MIGRATIONS {
        if applied.contains(&migration.version) {
            continue;
        }
        let fk_off = FK_OFF_MIGRATIONS.contains(&migration.version);
        let fk_was_on: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
        let toggle_fk = fk_off && fk_was_on == 1;
        if toggle_fk {
            conn.execute_batch("PRAGMA foreign_keys=OFF;")?;
        }
        let tx = conn.unchecked_transaction()?;
        if let Err(e) = tx.execute_batch(migration.up) {
            drop(tx);
            if toggle_fk {
                conn.execute_batch("PRAGMA foreign_keys=ON;")?;
            }
            return Err(e);
        }
        let now = crate::db::now_iso();
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            rusqlite::params![migration.version as i64, &now],
        )?;
        tx.commit()?;
        if toggle_fk {
            conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        }
        eprintln!(
            "Applied migration v{} ({})",
            migration.version, migration.name
        );
    }

    Ok(())
}

fn bootstrap_legacy(conn: &Connection) -> Result<()> {
    let migrations_count: i64 =
        conn.query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
            row.get(0)
        })?;
    if migrations_count > 0 {
        return Ok(());
    }

    let teams_exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='teams'",
        [],
        |row| row.get(0),
    )?;
    if teams_exists == 0 {
        return Ok(());
    }

    let now = crate::db::now_iso();
    conn.execute(
        "INSERT INTO schema_migrations (version, applied_at) VALUES (1, ?1)",
        rusqlite::params![&now],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        conn
    }

    fn table_exists(conn: &Connection, name: &str) -> bool {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                rusqlite::params![name],
                |row| row.get(0),
            )
            .unwrap();
        count > 0
    }

    fn applied_versions(conn: &Connection) -> Vec<u32> {
        let mut stmt = conn
            .prepare("SELECT version FROM schema_migrations ORDER BY version")
            .unwrap();
        stmt.query_map([], |row| row.get::<_, i64>(0).map(|v| v as u32))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }

    #[test]
    fn team_memberships_backfill_from_member_rows_and_reset_member_etags() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 44) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version])
                .unwrap();
        }
        let now = "2026-01-01T00:00:00.000Z";
        for sql in [
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1', 'T', 'T', ?1, ?1)",
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t2', 'U', 'U', ?1, ?1)",
            "INSERT INTO members (id, team_id, name, email, remote_id, created_at, updated_at) VALUES ('m1', 't1', 'M', 'm@x', 9, ?1, ?1)",
        ] {
            conn.execute(sql, rusqlite::params![now]).unwrap();
        }
        conn.execute_batch(
            "INSERT INTO list_etags (team_id, list, etag) VALUES ('t1', 'members', 'e'), ('t1', 'lanes', 'e');",
        )
        .unwrap();

        run(&conn).unwrap();

        let n = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(n("SELECT COUNT(*) FROM team_memberships WHERE team_id = 't1' AND member_id = 'm1'"), 1);
        assert_eq!(n("SELECT COUNT(*) FROM list_etags WHERE list = 'members'"), 0);
        assert_eq!(n("SELECT COUNT(*) FROM list_etags WHERE list = 'lanes'"), 1);
        // New member rows join the team they're stored for.
        conn.execute(
            "INSERT INTO members (id, team_id, name, email, remote_id, created_at, updated_at) VALUES ('m2', 't2', 'N', 'n@x', 10, ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        assert_eq!(n("SELECT COUNT(*) FROM team_memberships WHERE team_id = 't2' AND member_id = 'm2'"), 1);
    }

    #[test]
    fn fresh_install_applies_all_migrations() {
        let conn = open_mem();
        run(&conn).unwrap();

        for table in [
            "schema_migrations",
            "teams",
            "lanes",
            "issues",
            "sync_queue",
            "projects",
            "labels",
            "issue_labels",
            "project_labels",
            "members",
            "issue_dependencies",
            "comments",
            "issue_events",
            "notifications",
            "home_page",
            "issue_activity_entries",
            "issue_activity_state",
            "recurring_issues",
            "recurring_issue_labels",
            "team_memberships",
        ] {
            assert!(table_exists(&conn, table), "missing table: {}", table);
        }

        assert_eq!(
            applied_versions(&conn),
            MIGRATIONS.iter().map(|m| m.version).collect::<Vec<_>>()
        );
    }

    #[test]
    fn upgrade_from_v27_adds_the_recurring_issue_tables() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 28) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        assert!(!table_exists(&conn, "recurring_issues"));
        run(&conn).unwrap();
        assert!(table_exists(&conn, "recurring_issues"));
        assert!(table_exists(&conn, "recurring_issue_labels"));
        assert!(applied_versions(&conn).contains(&28));
    }

    #[test]
    fn upgrade_from_v28_adds_the_issue_recurring_issue_column() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 29) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        run(&conn).unwrap();
        conn.prepare("SELECT recurring_issue_id FROM issues").unwrap();
        assert!(applied_versions(&conn).contains(&29));
    }

    #[test]
    fn home_page_table_migration_moves_the_old_pull_cursor_value() {
        for (stored, want) in [
            ("team:7", ("team", 7, None)),
            ("view:~abc", ("view", 0, Some("abc".to_string()))),
        ] {
            let conn = open_mem();
            conn.execute_batch(
                "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
            )
            .unwrap();
            for m in MIGRATIONS.iter().filter(|m| m.version < 23) {
                conn.execute_batch(m.up).unwrap();
                conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
            }
            conn.execute(
                "INSERT INTO pull_cursors (team_id, resource, cursor) VALUES ('user', 'home_page', ?1)",
                [stored],
            )
            .unwrap();
            run(&conn).unwrap();
            let got: (String, i64, Option<String>) = conn
                .query_row("SELECT kind, remote_id, local_view_id FROM home_page WHERE id = 1", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .unwrap();
            assert_eq!((got.0.as_str(), got.1, got.2), want);
            let left: i64 = conn
                .query_row("SELECT COUNT(*) FROM pull_cursors WHERE resource = 'home_page'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(left, 0);
        }
    }

    #[test]
    fn issue_events_sync_queue_link_is_nullable_and_keeps_rows() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 26) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute("INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1', 'T', 'T', ?1, ?1)", [now]).unwrap();
        conn.execute("INSERT INTO lanes (id, name, position, team_id, created_at, updated_at) VALUES ('l1', 'B', 0, 't1', ?1, ?1)", [now]).unwrap();
        conn.execute("INSERT INTO issues (id, title, priority, lane_id, team_id, created_at, updated_at) VALUES ('i1', 'i', 4, 'l1', 't1', ?1, ?1)", [now]).unwrap();
        conn.execute("INSERT INTO issue_events (issue_id, kind, old_value, new_value, created_at) VALUES ('i1', 'title', 'a', 'b', ?1)", [now]).unwrap();
        // Apply only v26 (v27 would clear this unqueued row).
        conn.execute_batch(MIGRATIONS.iter().find(|m| m.version == 26).unwrap().up).unwrap();
        let row: (String, String, Option<i64>) = conn
            .query_row("SELECT kind, new_value, sync_queue_id FROM issue_events WHERE issue_id = 'i1'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        assert_eq!(row, ("title".to_string(), "b".to_string(), None));
        conn.execute("UPDATE issue_events SET sync_queue_id = 5", []).unwrap();
    }

    #[test]
    fn upgrade_keeps_only_queued_pending_changes_linked_to_their_own_entry() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 27) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute("INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1', 'T', 'T', ?1, ?1)", [now]).unwrap();
        conn.execute("INSERT INTO lanes (id, name, position, team_id, created_at, updated_at) VALUES ('l1', 'B', 0, 't1', ?1, ?1)", [now]).unwrap();
        for id in ["queued", "multi", "unqueued", "synced_only", "two", "dep_a", "dep_b", "dep_c"] {
            conn.execute("INSERT INTO issues (id, title, priority, lane_id, team_id, created_at, updated_at) VALUES (?1, 'i', 4, 'l1', 't1', ?2, ?2)", [id, now]).unwrap();
        }
        conn.execute("DELETE FROM issue_events", []).unwrap();
        let ev_at = |issue: &str, source: &str, kind: &str, at: &str| {
            conn.execute(
                "INSERT INTO issue_events (issue_id, source, kind, created_at) VALUES (?1, ?2, ?3, ?4)",
                [issue, source, kind, at],
            )
            .unwrap();
        };
        let ev = |issue: &str, source: &str, kind: &str| ev_at(issue, source, kind, now);
        let q_at = |issue: &str, entity: &str, synced: Option<&str>, at: &str| -> i64 {
            conn.execute(
                "INSERT INTO sync_queue (entity_type, entity_id, action, created_at, synced_at) VALUES (?1, ?2, 'update', ?3, ?4)",
                rusqlite::params![entity, issue, at, synced],
            )
            .unwrap();
            conn.last_insert_rowid()
        };
        let q = |issue: &str, entity: &str, synced: Option<&str>| q_at(issue, entity, synced, now);
        // queued: local edit + a sync row + a created row; one pending entry.
        ev("queued", "local", "title");
        ev("queued", "sync", "title");
        ev("queued", "local", "created");
        let q_queued = q("queued", "issue", None);
        // multi: two pending entries (plus a comment entry); the event is
        // not newer than either, so it links to the earliest one.
        ev("multi", "local", "priority");
        let q_multi = q("multi", "issue", None);
        q("multi", "issue", None);
        q("multi", "comment", None);
        // two: an event before each unsynced entry links to its own entry; an
        // event newer than every entry falls back to the latest.
        let (t1, t2, t3, t4) = (
            "2026-02-01T00:00:00.000Z",
            "2026-02-02T00:00:00.000Z",
            "2026-02-03T00:00:00.000Z",
            "2026-02-04T00:00:00.000Z",
        );
        ev_at("two", "local", "title", t1);
        let q_two_a = q_at("two", "issue", None, t2);
        ev_at("two", "local", "priority", t3);
        let q_two_b = q_at("two", "issue", None, t4);
        ev_at("two", "local", "status", "2026-02-05T00:00:00.000Z");
        // Dependency edits: events on both issues link to the unsynced
        // `dependency` entry for the edge (create via the edge row, delete via
        // the blocking issue's remote id in the payload).
        conn.execute("UPDATE issues SET remote_id = 77 WHERE id = 'dep_a'", []).unwrap();
        conn.execute(
            "INSERT INTO issue_dependencies (id, blocking_issue_id, blocked_issue_id, kind, direction, created_at, updated_at)
             VALUES ('d1', 'dep_a', 'dep_b', 'blocks', 'blocking', ?1, ?1)",
            [now],
        )
        .unwrap();
        let dep_q = |id: &str, action: &str, payload: Option<&str>, synced: Option<&str>| -> i64 {
            conn.execute(
                "INSERT INTO sync_queue (entity_type, entity_id, action, payload, created_at, synced_at) VALUES ('dependency', ?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![id, action, payload, t2, synced],
            )
            .unwrap();
            conn.last_insert_rowid()
        };
        let q_dep_create = dep_q("d1", "create", None, None);
        let dev = |issue: &str, kind: &str, old: Option<&str>, new: Option<&str>| {
            conn.execute(
                "INSERT INTO issue_events (issue_id, source, kind, old_ref, new_ref, created_at) VALUES (?1, 'local', ?2, ?3, ?4, ?5)",
                rusqlite::params![issue, kind, old, new, t1],
            )
            .unwrap();
        };
        dev("dep_a", "blocking", None, Some("dep_b"));
        dev("dep_b", "blocked_by", None, Some("dep_a"));
        // A removal whose edge row is gone.
        let q_dep_delete = dep_q("gone", "delete", Some(r#"{"issue_remote_id":77,"remote_id":5}"#), None);
        dev("dep_a", "blocking", Some("dep_b"), None);
        dev("dep_b", "blocked_by", Some("dep_a"), None);
        // An already-synced dependency entry does not count.
        conn.execute(
            "INSERT INTO issue_dependencies (id, blocking_issue_id, blocked_issue_id, kind, direction, created_at, updated_at)
             VALUES ('d2', 'dep_a', 'dep_c', 'blocks', 'blocking', ?1, ?1)",
            [now],
        )
        .unwrap();
        dep_q("d2", "create", None, Some(now));
        dev("dep_c", "blocked_by", None, Some("dep_a"));
        // unqueued: local edit but nothing pending.
        ev("unqueued", "local", "title");
        // synced_only: local edit whose only entry is already synced.
        ev("synced_only", "local", "title");
        q("synced_only", "issue", Some(now));

        run(&conn).unwrap();

        let mut stmt = conn
            .prepare("SELECT issue_id, kind, sync_queue_id FROM issue_events ORDER BY issue_id, id")
            .unwrap();
        let rows: Vec<(String, String, Option<i64>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        let row = |i: &str, k: &str, q: i64| (i.to_string(), k.to_string(), Some(q));
        assert_eq!(
            rows,
            vec![
                row("dep_a", "blocking", q_dep_create),
                row("dep_a", "blocking", q_dep_delete),
                row("dep_b", "blocked_by", q_dep_create),
                row("dep_b", "blocked_by", q_dep_delete),
                row("multi", "priority", q_multi),
                row("queued", "title", q_queued),
                row("two", "title", q_two_a),
                row("two", "priority", q_two_b),
                row("two", "status", q_two_b),
            ]
        );
    }

    #[test]
    fn upgrade_from_v33_deletes_archived_issues_and_drops_the_column() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 34) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute_batch(&format!(
            "INSERT INTO teams (id, name, identifier, archived_at, created_at, updated_at)
               VALUES ('t1', 'T', 'T', '{now}', '{now}', '{now}');
             INSERT INTO lanes (id, name, position, team_id, created_at, updated_at)
               VALUES ('l1', 'L', 0, 't1', '{now}', '{now}');
             INSERT INTO issues (id, title, priority, lane_id, team_id, remote_id, archived_at, created_at, updated_at)
               VALUES ('synced', 'a', 0, 'l1', 't1', 7, '{now}', '{now}', '{now}'),
                      ('local', 'b', 0, 'l1', 't1', NULL, '{now}', '{now}', '{now}');
             INSERT INTO issues (id, title, priority, lane_id, team_id, parent_issue_id, created_at, updated_at)
               VALUES ('live', 'c', 0, 'l1', 't1', 'synced', '{now}', '{now}');
             INSERT INTO comments (id, issue_id, body, created_at, updated_at)
               VALUES ('c1', 'synced', 'x', '{now}', '{now}'), ('c2', 'live', 'y', '{now}', '{now}');
             INSERT INTO issue_dependencies (id, blocking_issue_id, blocked_issue_id, created_at, updated_at)
               VALUES ('d1', 'synced', 'live', '{now}', '{now}');
             INSERT INTO sync_queue (entity_type, entity_id, action, created_at)
               VALUES ('issue', 'local', 'create', '{now}'), ('comment', 'c1', 'create', '{now}'),
                      ('issue', 'live', 'update', '{now}');
             INSERT INTO pull_cursors (team_id, resource, cursor)
               VALUES ('t1', 'issues', 'A'), ('t1', 'deleted', 'B');"
        ))
        .unwrap();

        run(&conn).unwrap();

        let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        let ids: Vec<String> = conn
            .prepare("SELECT id FROM issues")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(ids, ["live"]);
        assert_eq!(count("SELECT COUNT(*) FROM issues WHERE parent_issue_id IS NOT NULL"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM comments"), 1);
        assert_eq!(count("SELECT COUNT(*) FROM issue_dependencies"), 0);
        // Only the surviving issue's queued edit is still pending.
        let pending: String = conn
            .query_row("SELECT entity_id FROM sync_queue WHERE synced_at IS NULL", [], |r| r.get(0))
            .unwrap();
        assert_eq!(pending, "live");
        // Issue cursors reset; other resources keep theirs.
        assert_eq!(count("SELECT COUNT(*) FROM pull_cursors WHERE resource = 'issues'"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM pull_cursors WHERE resource = 'deleted'"), 1);
        // The team's archive state is untouched and the issue column is gone.
        assert_eq!(count("SELECT COUNT(*) FROM teams WHERE archived_at IS NOT NULL"), 1);
        assert_eq!(
            count("SELECT COUNT(*) FROM pragma_table_info('issues') WHERE name = 'archived_at'"),
            0
        );
    }

    #[test]
    fn upgrade_from_v34_adds_the_issues_team_index_and_analyzes_it() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 35) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute_batch(&format!(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at)
               VALUES ('t1', 'T', 'T', '{now}', '{now}');
             INSERT INTO lanes (id, name, position, team_id, created_at, updated_at)
               VALUES ('l1', 'L', 0, 't1', '{now}', '{now}');
             INSERT INTO issues (id, title, priority, lane_id, team_id, created_at, updated_at)
               VALUES ('i1', 'a', 0, 'l1', 't1', '{now}', '{now}'),
                      ('i2', 'b', 0, 'l1', 't1', '{now}', '{now}');"
        ))
        .unwrap();

        run(&conn).unwrap();

        let index_columns: Vec<String> = conn
            .prepare("SELECT name FROM pragma_index_info('idx_issues_team_deleted') ORDER BY seqno")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(index_columns, ["team_id", "deleted_at"]);
        // ANALYZE ran: the planner has statistics for the new index.
        let stats: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_stat1 WHERE idx = 'idx_issues_team_deleted'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stats, 1);
    }

    #[test]
    fn upgrade_from_v35_adds_the_open_tabs_table_and_keeps_data() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 36) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1', 'T', 'T', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        assert!(!table_exists(&conn, "open_tabs"));

        run(&conn).unwrap();

        assert!(table_exists(&conn, "open_tabs"));
        let teams: i64 = conn.query_row("SELECT COUNT(*) FROM teams", [], |r| r.get(0)).unwrap();
        assert_eq!(teams, 1);
    }

    #[test]
    fn upgrade_from_v36_adds_the_page_column_and_keeps_stored_tabs() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 37) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        conn.execute(
            "INSERT INTO open_tabs (position, kind, ref_id, is_active) VALUES (0, 'team', 't1', 1)",
            [],
        )
        .unwrap();

        run(&conn).unwrap();

        let page: Option<String> = conn
            .query_row("SELECT page FROM open_tabs WHERE position = 0", [], |r| r.get(0))
            .unwrap();
        assert_eq!(page, None);
    }

    #[test]
    fn upgrade_from_v37_adds_the_terminal_dirs_table_and_keeps_data() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 38) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1', 'T', 'T', 'x', 'x')",
            [],
        )
        .unwrap();
        assert!(!table_exists(&conn, "team_terminal_dirs"));

        run(&conn).unwrap();

        assert!(table_exists(&conn, "team_terminal_dirs"));
        let teams: i64 = conn.query_row("SELECT COUNT(*) FROM teams", [], |r| r.get(0)).unwrap();
        assert_eq!(teams, 1);
    }

    #[test]
    fn upgrade_from_v38_adds_the_terminal_records_table_and_keeps_data() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 39) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1', 'T', 'T', 'x', 'x')",
            [],
        )
        .unwrap();
        assert!(!table_exists(&conn, "terminal_records"));

        run(&conn).unwrap();

        assert!(table_exists(&conn, "terminal_records"));
        let teams: i64 = conn.query_row("SELECT COUNT(*) FROM teams", [], |r| r.get(0)).unwrap();
        assert_eq!(teams, 1);
    }

    #[test]
    fn upgrade_from_v39_adds_the_panel_states_table_and_keeps_data() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 40) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1', 'T', 'T', 'x', 'x')",
            [],
        )
        .unwrap();
        assert!(!table_exists(&conn, "panel_states"));

        run(&conn).unwrap();

        assert!(table_exists(&conn, "panel_states"));
        let teams: i64 = conn.query_row("SELECT COUNT(*) FROM teams", [], |r| r.get(0)).unwrap();
        assert_eq!(teams, 1);
    }

    #[test]
    fn upgrade_from_v45_gives_each_open_tab_an_id_and_moves_panels_onto_them() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 46) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        conn.execute_batch(
            "INSERT INTO open_tabs (position, kind, ref_id, is_active) VALUES
               (0, 'team', 't1', 1), (1, 'inbox', NULL, 0);
             INSERT INTO panel_states (tab_kind, tab_ref, visible, layout, panes, focused_pane)
               VALUES ('team', 't1', 1, 'grid', '[]', 0),
                      ('team', 'closed', 1, 'single', '[]', 0),
                      ('implicit', '', 0, 'columns', '[]', 0);",
        )
        .unwrap();

        run(&conn).unwrap();

        let ids: Vec<String> = conn
            .prepare("SELECT tab_id FROM open_tabs ORDER BY position")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
        assert!(ids.iter().all(|id| id.len() == 32));
        // `layout` is gone after v50, so tell the rows apart by `visible`.
        let visible_of = |id: &str| -> Option<i64> {
            conn.query_row("SELECT visible FROM panel_states WHERE tab_id = ?1", [id], |r| r.get(0)).ok()
        };
        assert_eq!(visible_of(&ids[0]), Some(1));
        assert_eq!(visible_of(""), Some(0));
        let rows: i64 = conn.query_row("SELECT COUNT(*) FROM panel_states", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 2, "the panel of a Tab that isn't open is dropped");
    }

    #[test]
    fn upgrade_from_v48_adds_the_nullable_tree_column_and_keeps_rows() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version <= 48) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        conn.execute(
            "INSERT INTO panel_states (tab_id, visible, layout, panes, focused_pane)
             VALUES ('', 1, 'grid', '[]', 0)",
            [],
        )
        .unwrap();

        run(&conn).unwrap();

        let tree: Option<String> =
            conn.query_row("SELECT tree FROM panel_states WHERE tab_id = ''", [], |r| r.get(0)).unwrap();
        assert_eq!(tree, None);
        let rows: i64 = conn.query_row("SELECT COUNT(*) FROM panel_states", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn upgrade_from_v49_drops_the_old_layout_columns_and_keeps_every_tree_group_and_height() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version <= 49) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        conn.execute_batch(
            r#"INSERT INTO panel_states (tab_id, visible, height, layout, panes, focused_pane, splits, groups, tree)
               VALUES ('a', 1, 310.5, 'tree', '[]', 1, '[[0,0,0,0],[0,0,0,0]]',
                       '[{"tree":{"pane":"k3"},"focused":0}]', '{"pane":"k1"}'),
                      ('', 0, NULL, 'grid', '["k1",null,null,null]', 2, NULL, NULL, NULL);"#,
        )
        .unwrap();

        run(&conn).unwrap();

        let cols: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('panel_states') ORDER BY cid")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        assert_eq!(cols, ["tab_id", "visible", "height", "focused_pane", "groups", "tree", "claude"]);
        type Row = (i64, Option<f64>, i64, Option<String>, Option<String>);
        let row = |id: &str| -> Row {
            conn.query_row(
                "SELECT visible, height, focused_pane, groups, tree FROM panel_states WHERE tab_id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap()
        };
        assert_eq!(
            row("a"),
            (
                1,
                Some(310.5),
                1,
                Some(r#"[{"tree":{"pane":"k3"},"focused":0}]"#.into()),
                Some(r#"{"pane":"k1"}"#.into())
            )
        );
        assert_eq!(row(""), (0, None, 2, None, None), "a row with no tree is kept, to load as a default panel");
    }

    #[test]
    fn upgrade_from_v46_puts_each_terminal_record_in_the_tab_for_its_project_else_its_team_else_a_new_one() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 47) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        conn.execute_batch(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES
               ('t1', 'T1', 'T1', 'x', 'x'), ('t2', 'T2', 'T2', 'x', 'x'), ('t3', 'T3', 'T3', 'x', 'x');
             INSERT INTO open_tabs (position, kind, ref_id, is_active, tab_id) VALUES
               (0, 'team', 't1', 1, 'tab-team-1'), (1, 'project', 'p1', 0, 'tab-project-1'),
               (2, 'team', 't2', 0, 'tab-team-2');
             INSERT INTO terminal_records (id, team_id, name, cwd, position, project_id) VALUES
               ('r-team', 't1', 'a', NULL, 0, NULL),
               ('r-project', 't1', 'b', NULL, 1, 'p1'),
               ('r-project-no-tab-team-has', 't2', 'c', '/w', 2, 'p9'),
               ('r-new-team', 't3', 'd', NULL, 3, NULL),
               ('r-new-team-2', 't3', 'e', NULL, 4, NULL),
               ('r-new-project', 't3', 'f', NULL, 5, 'p7');",
        )
        .unwrap();

        run(&conn).unwrap();

        let tab_of = |key: &str| -> String {
            conn.query_row("SELECT tab_id FROM terminal_records WHERE id = ?1", [key], |r| r.get(0)).unwrap()
        };
        assert_eq!(tab_of("r-team"), "tab-team-1");
        assert_eq!(tab_of("r-project"), "tab-project-1");
        assert_eq!(tab_of("r-project-no-tab-team-has"), "tab-team-2");
        assert_eq!(tab_of("r-new-team"), tab_of("r-new-team-2"), "records for one page share the new Tab");
        assert_ne!(tab_of("r-new-team"), tab_of("r-new-project"));
        let new_tab = |tab: &str| -> (String, Option<String>, i64) {
            conn.query_row(
                "SELECT kind, ref_id, is_active FROM open_tabs WHERE tab_id = ?1",
                [tab],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
        };
        assert_eq!(new_tab(&tab_of("r-new-team")), ("team".into(), Some("t3".into()), 0));
        assert_eq!(new_tab(&tab_of("r-new-project")), ("project".into(), Some("p7".into()), 0));
        let tabs: i64 = conn.query_row("SELECT COUNT(*) FROM open_tabs", [], |r| r.get(0)).unwrap();
        assert_eq!(tabs, 5, "two Tabs were opened");
        // Every other column survives, and a record no longer goes with its team.
        let cwd: Option<String> = conn
            .query_row("SELECT cwd FROM terminal_records WHERE id = 'r-project-no-tab-team-has'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(cwd.as_deref(), Some("/w"));
        conn.execute("DELETE FROM teams WHERE id = 't3'", []).unwrap();
        let left: i64 = conn.query_row("SELECT COUNT(*) FROM terminal_records", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 6);
    }

    #[test]
    fn upgrade_from_v42_adds_the_team_role_column_and_keeps_teams() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 43) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at)
             VALUES ('t1', 'T', 'T', 'x', 'x')",
            [],
        )
        .unwrap();

        run(&conn).unwrap();

        let role: Option<String> = conn
            .query_row("SELECT role FROM teams WHERE id = 't1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(role, None);
    }

    #[test]
    fn upgrade_from_v40_adds_the_sidebar_layout_tables_and_keeps_data() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 42) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at)
             VALUES ('t1', 'T', 'T', 'x', 'x')",
            [],
        )
        .unwrap();

        run(&conn).unwrap();

        for table in ["sidebar_groups", "sidebar_group_teams", "sidebar_team_order", "sidebar_layout_state"] {
            assert!(table_exists(&conn, table), "{table} missing");
        }
        let teams: i64 = conn.query_row("SELECT COUNT(*) FROM teams", [], |r| r.get(0)).unwrap();
        assert_eq!(teams, 1);
    }

    #[test]
    fn idempotent_when_run_twice() {
        let conn = open_mem();
        run(&conn).unwrap();
        run(&conn).unwrap();
        assert_eq!(
            applied_versions(&conn),
            MIGRATIONS.iter().map(|m| m.version).collect::<Vec<_>>()
        );
    }

    #[test]
    fn legacy_install_marks_v1_applied() {
        let conn = open_mem();
        // Simulate a pre-migration-runner DB by running v1 SQL only.
        conn.execute_batch(MIGRATIONS[0].up).unwrap();
        assert!(table_exists(&conn, "teams"));
        assert!(!table_exists(&conn, "schema_migrations"));

        run(&conn).unwrap();

        // v1 should be marked applied without re-running, and v2..v8 newly applied.
        assert_eq!(
            applied_versions(&conn),
            MIGRATIONS.iter().map(|m| m.version).collect::<Vec<_>>()
        );
        assert!(table_exists(&conn, "projects"));
        assert!(table_exists(&conn, "issue_dependencies"));
        assert!(table_exists(&conn, "comments"));
    }

    #[test]
    fn legacy_data_preserved_through_upgrade() {
        let conn = open_mem();
        conn.execute_batch(MIGRATIONS[0].up).unwrap();

        let now = "2026-01-01T00:00:00.000Z";
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at)
             VALUES ('t1', 'Old Team', 'OLD', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO lanes (id, name, position, team_id, created_at, updated_at)
             VALUES ('l1', 'Backlog', 0, 't1', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO issues (id, title, priority, lane_id, team_id, created_at, updated_at)
             VALUES ('i1', 'Old Issue', 2, 'l1', 't1', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();

        run(&conn).unwrap();

        let team_name: String = conn
            .query_row("SELECT name FROM teams WHERE id='t1'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(team_name, "Old Team");

        let issue_title: String = conn
            .query_row("SELECT title FROM issues WHERE id='i1'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(issue_title, "Old Issue");

        // v10 backfills a 'created' event, but v27 clears it: Activity now
        // comes from the server.
        let events: i64 = conn
            .query_row("SELECT COUNT(*) FROM issue_events WHERE issue_id='i1'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(events, 0);

        // New columns exist on legacy rows.
        let counter: i64 = conn
            .query_row("SELECT issue_counter FROM teams WHERE id='t1'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(counter, 0);
    }

    #[test]
    fn projects_status_nullable_keeps_rows_and_join_rows() {
        let conn = open_mem();
        // Stop before v12 to seed data under the old NOT NULL schema.
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 15) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at)
             VALUES ('t1', 'T', 'T', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO projects (id, team_id, name, status, created_at, updated_at)
             VALUES ('p1', 't1', 'P', 'started', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO labels (id, team_id, name, created_at, updated_at)
             VALUES ('lb', 't1', 'L', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_labels (project_id, label_id, created_at, updated_at)
             VALUES ('p1', 'lb', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();

        run(&conn).unwrap();

        let status: Option<String> = conn
            .query_row("SELECT status FROM projects WHERE id='p1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(status.as_deref(), Some("started"));
        let joins: i64 = conn
            .query_row("SELECT COUNT(*) FROM project_labels", [], |r| r.get(0))
            .unwrap();
        assert_eq!(joins, 1, "rebuild must not cascade into project_labels");
        conn.execute(
            "INSERT INTO projects (id, team_id, name, status, created_at, updated_at)
             VALUES ('p2', 't1', 'Q', NULL, ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        let fk: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1, "foreign_keys restored");
    }

    #[test]
    fn comments_owner_rebuild_keeps_rows_and_allows_project_owner() {
        let conn = open_mem();
        // Seed under the old NOT NULL issue_id schema (before v20).
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 20) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        let now = "2026-01-01T00:00:00.000Z";
        for sql in [
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1', 'T', 'T', ?1, ?1)",
            "INSERT INTO lanes (id, name, position, team_id, created_at, updated_at) VALUES ('l1', 'B', 0, 't1', ?1, ?1)",
            "INSERT INTO issues (id, title, priority, lane_id, team_id, created_at, updated_at) VALUES ('i1', 'I', 4, 'l1', 't1', ?1, ?1)",
            "INSERT INTO projects (id, team_id, name, created_at, updated_at) VALUES ('p1', 't1', 'P', ?1, ?1)",
            "INSERT INTO members (id, team_id, name, email, remote_id, created_at, updated_at) VALUES ('m1', 't1', 'M', 'm@x', 9, ?1, ?1)",
            "INSERT INTO comments (id, remote_id, issue_id, author_id, body, parent_id, created_at, updated_at) VALUES ('c1', 100, 'i1', 'm1', 'top', NULL, ?1, ?1)",
            "INSERT INTO comments (id, remote_id, issue_id, author_id, body, parent_id, created_at, updated_at) VALUES ('c2', NULL, 'i1', NULL, 'reply', 'c1', ?1, ?1)",
        ] {
            conn.execute(sql, rusqlite::params![now]).unwrap();
        }

        run(&conn).unwrap();

        type CommentRow = (String, Option<i64>, Option<String>, Option<String>, Option<String>, Option<String>);
        let rows: Vec<CommentRow> = conn
            .prepare("SELECT id, remote_id, issue_id, project_id, parent_id, author_id FROM comments ORDER BY id")
            .unwrap()
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(
            rows,
            vec![
                ("c1".into(), Some(100), Some("i1".into()), None, None, Some("m1".into())),
                ("c2".into(), None, Some("i1".into()), None, Some("c1".into()), None),
            ]
        );

        // A project-owned comment stores; zero or two owners are rejected.
        conn.execute(
            "INSERT INTO comments (id, project_id, body, created_at, updated_at) VALUES ('c3', 'p1', 'b', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        for owners in ["NULL, NULL", "'i1', 'p1'"] {
            let bad = conn.execute(
                &format!("INSERT INTO comments (id, issue_id, project_id, body, created_at, updated_at) VALUES ('x', {owners}, 'b', ?1, ?1)"),
                rusqlite::params![now],
            );
            assert!(bad.is_err(), "owner {owners} should violate the CHECK");
        }
    }

    #[test]
    fn issue_activity_entries_unique_and_cascade() {
        let conn = open_mem();
        run(&conn).unwrap();
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute("INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1','T','T',?1,?1)", rusqlite::params![now]).unwrap();
        conn.execute("INSERT INTO lanes (id, name, position, team_id, created_at, updated_at) VALUES ('l1','B',0,'t1',?1,?1)", rusqlite::params![now]).unwrap();
        conn.execute("INSERT INTO issues (id, title, priority, lane_id, team_id, created_at, updated_at) VALUES ('i1','i',4,'l1','t1',?1,?1)", rusqlite::params![now]).unwrap();
        let ins = |cursor: &str| {
            conn.execute(
                "INSERT INTO issue_activity_entries (issue_id, entry_cursor, entry_type, created_at) VALUES ('i1', ?1, 'comment', ?2)",
                rusqlite::params![cursor, now],
            )
        };
        ins("comment:5").unwrap();
        ins("event:5").unwrap(); // same bare id, different type
        assert!(ins("comment:5").is_err(), "duplicate cursor must violate UNIQUE");
        conn.execute("DELETE FROM issues WHERE id='i1'", []).unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM issue_activity_entries", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "rows cascade with the issue");
    }

    #[test]
    fn attachments_table_added_to_existing_db_and_checks_enums() {
        let conn = open_mem();
        conn.execute_batch("CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);").unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 30) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        assert!(!table_exists(&conn, "attachments"));
        run(&conn).unwrap();
        assert!(table_exists(&conn, "attachments"));
        let ins = |kind: &str, state: &str| {
            conn.execute(
                "INSERT INTO attachments (id, owner_kind, owner_id, filename, created_at, upload_state)
                 VALUES (lower(hex(randomblob(8))), ?1, 'o', 'f', 'c', ?2)",
                rusqlite::params![kind, state],
            )
        };
        assert!(ins("issue", "synced").is_ok());
        assert!(ins("comment", "failed").is_ok());
        assert!(ins("team", "synced").is_err());
        assert!(ins("issue", "uploading").is_err());
    }

    #[test]
    fn issue_activity_entries_added_to_existing_db() {
        let conn = open_mem();
        conn.execute_batch("CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);").unwrap();
        for m in MIGRATIONS.iter().filter(|m| m.version < 24) {
            conn.execute_batch(m.up).unwrap();
            conn.execute("INSERT INTO schema_migrations VALUES (?1, 'x')", rusqlite::params![m.version]).unwrap();
        }
        assert!(!table_exists(&conn, "issue_activity_entries"));
        run(&conn).unwrap();
        assert!(table_exists(&conn, "issue_activity_entries"));
    }

    #[test]
    fn issue_dependencies_unique_constraint() {
        let conn = open_mem();
        run(&conn).unwrap();
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at)
             VALUES ('t1', 'T', 'T', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO lanes (id, name, position, team_id, created_at, updated_at)
             VALUES ('l1', 'B', 0, 't1', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        for id in ["a", "b"] {
            conn.execute(
                "INSERT INTO issues (id, title, priority, lane_id, team_id, created_at, updated_at)
                 VALUES (?1, 'i', 4, 'l1', 't1', ?2, ?2)",
                rusqlite::params![id, now],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO issue_dependencies (id, blocking_issue_id, blocked_issue_id, created_at, updated_at)
             VALUES ('d1', 'a', 'b', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        let dup = conn.execute(
            "INSERT INTO issue_dependencies (id, blocking_issue_id, blocked_issue_id, created_at, updated_at)
             VALUES ('d2', 'a', 'b', ?1, ?1)",
            rusqlite::params![now],
        );
        assert!(
            dup.is_err(),
            "expected UNIQUE violation on duplicate dependency"
        );
    }

    #[test]
    fn issue_activity_state_one_row_per_issue_and_cascades() {
        let conn = open_mem();
        run(&conn).unwrap();
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at)
             VALUES ('t1', 'T', 'T', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO lanes (id, name, position, team_id, created_at, updated_at)
             VALUES ('l1', 'B', 0, 't1', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO issues (id, title, priority, lane_id, team_id, created_at, updated_at)
             VALUES ('i1', 'i', 4, 'l1', 't1', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO issue_activity_state (issue_id, cursor, fully_fetched) VALUES ('i1', 'c', 1)",
            [],
        )
        .unwrap();
        let dup = conn.execute("INSERT INTO issue_activity_state (issue_id) VALUES ('i1')", []);
        assert!(dup.is_err(), "at most one row per issue");

        conn.execute("DELETE FROM issues WHERE id = 'i1'", []).unwrap();
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM issue_activity_state", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "state row should cascade with the issue");
    }
}
