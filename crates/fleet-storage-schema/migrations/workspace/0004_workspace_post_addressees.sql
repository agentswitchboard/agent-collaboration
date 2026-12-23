CREATE TABLE workspace_post_addressees (
    post_addressee_id TEXT PRIMARY KEY NOT NULL,
    post_id TEXT NOT NULL REFERENCES workspace_posts(post_id),
    target_kind TEXT NOT NULL,
    target_id TEXT NOT NULL,
    target_role TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE UNIQUE INDEX post_addressees_by_target
    ON workspace_post_addressees(target_kind, target_id, target_role, post_id DESC);
CREATE INDEX post_addressees_by_post
    ON workspace_post_addressees(post_id, post_addressee_id);

CREATE INDEX project_roles_active_by_holder
    ON workspace_project_roles(holder, project_id, role)
    WHERE ended_at IS NULL;

CREATE INDEX deliverable_roles_active_by_holder
    ON workspace_deliverable_roles(holder, deliverable_id, role)
    WHERE ended_at IS NULL;
