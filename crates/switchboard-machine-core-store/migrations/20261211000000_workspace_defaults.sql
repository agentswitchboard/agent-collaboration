-- NULL is the Mac default. Folder overrides use a nonempty canonical absolute path.
CREATE TABLE workspace_defaults (
    default_id TEXT PRIMARY KEY NOT NULL,
    folder_path TEXT,
    workspace_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX workspace_defaults_by_scope ON workspace_defaults (COALESCE(folder_path, ''));
