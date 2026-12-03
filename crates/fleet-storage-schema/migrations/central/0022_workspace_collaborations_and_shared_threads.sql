-- Bilateral workspace collaboration provenance metadata and explicit O(1) shared-thread
-- invitations (workspace-collaboration/DEL-01, R1, R2, D1).
-- Zero SQL enum CHECK constraints: `state` is validated strictly in Rust via
-- `workspace_model::workspace_collaboration_wire::WorkspaceCollaborationState`.
ALTER TABLE workspace_collaborations
    ADD COLUMN proposed_by_workspace_id TEXT REFERENCES directory_workspaces(workspace_id);
ALTER TABLE workspace_collaborations
    ADD COLUMN proposed_by_person_id TEXT;
ALTER TABLE workspace_collaborations
    ADD COLUMN accepted_by_workspace_id TEXT REFERENCES directory_workspaces(workspace_id);
ALTER TABLE workspace_collaborations
    ADD COLUMN accepted_by_person_id TEXT;
ALTER TABLE workspace_collaborations
    ADD COLUMN accepted_at TEXT;
ALTER TABLE workspace_collaborations
    ADD COLUMN revoked_by_workspace_id TEXT REFERENCES directory_workspaces(workspace_id);
ALTER TABLE workspace_collaborations
    ADD COLUMN revoked_by_person_id TEXT;
ALTER TABLE workspace_collaborations
    ADD COLUMN revoked_at TEXT;

CREATE INDEX workspace_collaborations_by_workspace_a
    ON workspace_collaborations (workspace_a_id, collaboration_id);
CREATE INDEX workspace_collaborations_by_workspace_b
    ON workspace_collaborations (workspace_b_id, collaboration_id);

-- Explicit shared-thread invitations (R1, R2).
-- Composite primary key (host_workspace_id, thread_id, invited_workspace_id) enforces
-- one invitation per (host workspace, thread, invited workspace) triple and serves O(1)
-- point lookups at CP2/CP3 and host-scoped discovery without scanning unshared threads.
CREATE TABLE workspace_shared_threads (
    host_workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    thread_id TEXT NOT NULL,
    invited_workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    collaboration_id TEXT NOT NULL REFERENCES workspace_collaborations(collaboration_id),
    invited_by_person_id TEXT NOT NULL,
    invited_at TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (host_workspace_id, thread_id, invited_workspace_id)
);

CREATE INDEX workspace_shared_threads_by_invited
    ON workspace_shared_threads (invited_workspace_id, thread_id, host_workspace_id);
CREATE INDEX workspace_shared_threads_by_collaboration
    ON workspace_shared_threads (collaboration_id, thread_id);
