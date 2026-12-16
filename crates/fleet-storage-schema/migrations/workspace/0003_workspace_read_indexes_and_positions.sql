-- Denormalized creation position / monotonic insertion ordinal for indexed keyset
-- pagination without correlated workspace_changes scans or O(N^2) COUNT(*) subqueries.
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

-- Recover the creation change, never a later edit. A missing positive position
-- yields NULL so the column constraint rolls back the entire migration.
UPDATE workspace_areas
SET created_position = (
    SELECT MIN(c.position)
    FROM workspace_changes c
    WHERE c.item_kind = 'area'
      AND c.item_id = workspace_areas.area_id
      AND c.change_kind = 'created'
      AND c.position > 0
);

UPDATE workspace_projects
SET created_position = (
    SELECT MIN(c.position)
    FROM workspace_changes c
    WHERE c.item_kind = 'project'
      AND c.item_id = workspace_projects.project_id
      AND c.change_kind = 'created'
      AND c.position > 0
);

UPDATE workspace_initiatives
SET created_position = (
    SELECT MIN(c.position)
    FROM workspace_changes c
    WHERE c.item_kind = 'initiative'
      AND c.item_id = workspace_initiatives.initiative_id
      AND c.change_kind = 'created'
      AND c.position > 0
);

UPDATE workspace_deliverables
SET created_position = (
    SELECT MIN(c.position)
    FROM workspace_changes c
    WHERE c.item_kind = 'deliverable'
      AND c.item_id = workspace_deliverables.deliverable_id
      AND c.change_kind = 'created'
      AND c.position > 0
);

UPDATE workspace_issues
SET created_position = (
    SELECT MIN(c.position)
    FROM workspace_changes c
    WHERE c.item_kind = 'issue'
      AND c.item_id = workspace_issues.issue_id
      AND c.change_kind = 'created'
      AND c.position > 0
);

UPDATE workspace_threads
SET created_position = (
    SELECT MIN(c.position)
    FROM workspace_changes c
    WHERE c.item_kind = 'thread'
      AND c.item_id = workspace_threads.thread_id
      AND c.change_kind = 'created'
      AND c.position > 0
);

UPDATE workspace_posts
SET created_position = (
    SELECT MIN(c.position)
    FROM workspace_changes c
    WHERE c.item_kind = 'post'
      AND c.item_id = workspace_posts.post_id
      AND c.change_kind = 'posted'
      AND c.position > 0
);

UPDATE workspace_work_log_entries
SET created_position = (
    SELECT MIN(c.position)
    FROM workspace_changes c
    WHERE c.item_kind = 'workLogEntry'
      AND c.item_id = workspace_work_log_entries.entry_id
      AND c.change_kind = 'created'
      AND c.position > 0
);

UPDATE workspace_backlog_items
SET created_position = (
    SELECT MIN(c.position)
    FROM workspace_changes c
    WHERE c.item_kind = 'backlogItem'
      AND c.item_id = workspace_backlog_items.item_id
      AND c.change_kind = 'created'
      AND c.position > 0
);

UPDATE workspace_item_references
SET created_position = (
    SELECT MIN(c.position)
    FROM workspace_changes c
    WHERE c.item_kind = 'reference'
      AND c.item_id = workspace_item_references.reference_id
      AND c.change_kind = 'created'
      AND c.position > 0
);

UPDATE workspace_links
SET created_position = (
    SELECT MIN(c.position)
    FROM workspace_changes c
    WHERE c.item_kind = 'link'
      AND c.item_id = workspace_links.link_id
      AND c.change_kind = 'created'
      AND c.position > 0
);

-- Members and roles used primary-key order before positions were stored.
-- Rank all assignments, including ended memberships and grants.
UPDATE workspace_thread_members
SET created_position = ranked.pos
FROM (
    SELECT thread_member_id, ROW_NUMBER() OVER (ORDER BY thread_member_id) AS pos
    FROM workspace_thread_members
) AS ranked
WHERE workspace_thread_members.thread_member_id = ranked.thread_member_id;

UPDATE workspace_project_roles
SET created_position = ranked.pos
FROM (
    SELECT project_role_id, ROW_NUMBER() OVER (ORDER BY project_role_id) AS pos
    FROM workspace_project_roles
) AS ranked
WHERE workspace_project_roles.project_role_id = ranked.project_role_id;

UPDATE workspace_deliverable_roles
SET created_position = ranked.pos
FROM (
    SELECT deliverable_role_id, ROW_NUMBER() OVER (ORDER BY deliverable_role_id) AS pos
    FROM workspace_deliverable_roles
) AS ranked
WHERE workspace_deliverable_roles.deliverable_role_id = ranked.deliverable_role_id;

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

-- Thread members (B02, B4 O(1) MAX, B5 uniqueness, P1-S1, N9: Show{Thread} uses existing thread_members_current)
CREATE UNIQUE INDEX thread_members_by_position ON workspace_thread_members(created_position);
CREATE INDEX thread_members_by_thread_position ON workspace_thread_members(thread_id, created_position);
CREATE INDEX thread_members_joined_by_thread_position ON workspace_thread_members(thread_id, created_position) WHERE left_at IS NULL;
CREATE INDEX thread_members_active_by_actor ON workspace_thread_members(actor_identity_id, thread_id) WHERE left_at IS NULL;

-- Project & deliverable roles (B02, B4 O(1) MAX, B5 uniqueness, P1-S1, N4: holder indexes deferred to R1-2b)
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
