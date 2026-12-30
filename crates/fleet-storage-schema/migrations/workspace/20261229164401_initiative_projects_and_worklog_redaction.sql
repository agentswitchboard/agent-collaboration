CREATE TABLE workspace_initiative_projects (
    initiative_project_id TEXT PRIMARY KEY,
    initiative_id TEXT NOT NULL REFERENCES workspace_initiatives(initiative_id),
    project_id TEXT NOT NULL REFERENCES workspace_projects(project_id),
    ordinal INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX initiative_projects_unique_pair ON workspace_initiative_projects(initiative_id, project_id);
CREATE UNIQUE INDEX initiative_projects_order ON workspace_initiative_projects(initiative_id, ordinal);
CREATE INDEX initiatives_by_project ON workspace_initiative_projects(project_id, initiative_id);

ALTER TABLE workspace_work_log_entries ADD COLUMN text_deleted_at TEXT;
ALTER TABLE workspace_work_log_entries ADD COLUMN text_deleted_by_person_id TEXT;
