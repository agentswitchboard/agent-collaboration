-- Denormalized creation position / monotonic insertion ordinal for indexed keyset
-- pagination without correlated workspace_changes scans or O(N^2) COUNT(*) subqueries (D167 R1-2a).
ALTER TABLE workspace_areas ADD COLUMN created_position INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workspace_projects ADD COLUMN created_position INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workspace_initiatives ADD COLUMN created_position INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workspace_deliverables ADD COLUMN created_position INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workspace_issues ADD COLUMN created_position INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workspace_threads ADD COLUMN created_position INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workspace_posts ADD COLUMN created_position INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workspace_work_log_entries ADD COLUMN created_position INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workspace_backlog_items ADD COLUMN created_position INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workspace_item_references ADD COLUMN created_position INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workspace_links ADD COLUMN created_position INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workspace_thread_members ADD COLUMN created_position INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workspace_project_roles ADD COLUMN created_position INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workspace_deliverable_roles ADD COLUMN created_position INTEGER NOT NULL DEFAULT 0;

DROP INDEX work_log_by_project;
DROP INDEX item_references_by_target;

-- Areas
CREATE UNIQUE INDEX areas_by_position ON workspace_areas(created_position);
CREATE INDEX areas_open_by_position ON workspace_areas(created_position) WHERE state = 'open';

-- Initiatives
CREATE UNIQUE INDEX initiatives_by_position ON workspace_initiatives(created_position);

-- Projects
CREATE UNIQUE INDEX projects_by_position ON workspace_projects(created_position);
CREATE INDEX projects_by_area_position ON workspace_projects(area_id, created_position);

-- Deliverables
CREATE UNIQUE INDEX deliverables_by_position ON workspace_deliverables(created_position);
CREATE INDEX deliverables_by_project_position ON workspace_deliverables(project_id, created_position);

-- Issues
CREATE UNIQUE INDEX issues_by_position ON workspace_issues(created_position);
CREATE INDEX issues_by_deliverable_position ON workspace_issues(deliverable_id, created_position);

-- Threads
CREATE UNIQUE INDEX threads_by_position ON workspace_threads(created_position);
CREATE INDEX threads_by_area_position ON workspace_threads(area_id, created_position);
CREATE INDEX threads_by_creator ON workspace_threads(creator, thread_id);

-- Posts
CREATE UNIQUE INDEX posts_by_position ON workspace_posts(created_position);
CREATE INDEX posts_by_thread_position ON workspace_posts(thread_id, created_position);

-- Work log & tags (B08, N2: single covering index serves both ordered hydration and entry_id+tag lookups)
CREATE UNIQUE INDEX work_log_by_position ON workspace_work_log_entries(created_position);
CREATE INDEX work_log_by_project_position ON workspace_work_log_entries(project_id, created_position);
CREATE INDEX work_log_tags_by_entry ON workspace_work_log_tags(entry_id, work_log_tag_id, tag);

-- Backlog
CREATE UNIQUE INDEX backlog_by_position ON workspace_backlog_items(created_position);
CREATE INDEX backlog_by_area_position ON workspace_backlog_items(area_id, created_position);

-- References & Links
CREATE UNIQUE INDEX item_references_by_position ON workspace_item_references(created_position);
CREATE INDEX item_references_by_source_position ON workspace_item_references(source_kind, source_id, created_position);
CREATE INDEX item_references_by_target_position ON workspace_item_references(target_kind, target_id, created_position);
CREATE UNIQUE INDEX links_by_position ON workspace_links(created_position);
CREATE INDEX links_by_source_position ON workspace_links(source_kind, source_id, created_position);

-- Thread members (B02, B4 O(1) MAX, B5 uniqueness, P1-S1; N9: Show{Thread} uses existing thread_members_current)
CREATE UNIQUE INDEX thread_members_by_position ON workspace_thread_members(created_position);
CREATE INDEX thread_members_by_thread_position ON workspace_thread_members(thread_id, created_position);
CREATE INDEX thread_members_joined_by_thread_position ON workspace_thread_members(thread_id, created_position) WHERE left_at IS NULL;
CREATE INDEX thread_members_active_by_actor ON workspace_thread_members(actor_identity_id, thread_id) WHERE left_at IS NULL;

-- Project & deliverable roles (B02, B4 O(1) MAX, B5 uniqueness, P1-S1; N4: holder indexes deferred to R1-2b)
CREATE UNIQUE INDEX project_roles_by_position ON workspace_project_roles(created_position);
CREATE INDEX project_roles_by_project_position ON workspace_project_roles(project_id, created_position);
CREATE INDEX project_roles_active_by_project_position ON workspace_project_roles(project_id, created_position) WHERE ended_at IS NULL;
CREATE UNIQUE INDEX deliverable_roles_by_position ON workspace_deliverable_roles(created_position);
CREATE INDEX deliverable_roles_by_deliverable_position ON workspace_deliverable_roles(deliverable_id, created_position);
CREATE INDEX deliverable_roles_active_by_deliverable_position ON workspace_deliverable_roles(deliverable_id, created_position) WHERE ended_at IS NULL;

-- Keep malformed scope candidates reachable by the Inbox decoder without
-- walking a reader's valid marks. Match the predicate in mark_scopes.
CREATE INDEX read_marks_non_canonical_by_actor ON workspace_read_marks(actor_identity_id, scope)
WHERE scope <> '{"kind":"inbox"}' AND scope NOT LIKE '{"kind":"thread","thread_id":"%"}';
