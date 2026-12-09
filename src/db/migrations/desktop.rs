//! Desktop-only migrations (tabs, terminals, panels, Claude archive, host
//! import). New desktop versions take 1000 and up (ADR 0017).

use jait_data::db::migrations::Migration;

pub const DESKTOP: &[Migration] = &[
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
    Migration {
        version: 1000,
        name: "project_terminal_dirs_follow_their_project",
        up: "
            -- A project's Terminal folder goes when the project does (a team purge
            -- deletes its projects). The shared purge knows nothing of this table.
            CREATE TRIGGER project_terminal_dirs_follow_project
            AFTER DELETE ON projects
            BEGIN
                DELETE FROM project_terminal_dirs WHERE project_id = OLD.id;
            END;
        ",
    },
];
