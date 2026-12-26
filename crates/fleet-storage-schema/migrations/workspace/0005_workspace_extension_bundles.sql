-- Declarative skills only. Central owns workspace MCP attachments separately.
CREATE TABLE workspace_extension_bundles (
    bundle_id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT NOT NULL UNIQUE,
    bundle_revision INTEGER NOT NULL,
    digest TEXT NOT NULL,
    bundle_json TEXT NOT NULL,
    updated_by_person_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE workspace_extension_projections (
    projection_id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT NOT NULL,
    machine_id TEXT NOT NULL,
    harness TEXT NOT NULL,
    target_revision INTEGER NOT NULL,
    observed_revision INTEGER,
    observed_digest TEXT,
    state TEXT NOT NULL,
    last_error_code TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX idx_workspace_ext_proj_page
    ON workspace_extension_projections (workspace_id, machine_id, harness);
