-- /btw uses ephemeral_side_forks for one-shot harness cleanup. It has no Central
-- registration, owner lease or follow stream. Answer or startup cleanup deletes it.
-- D232 /side registers a hidden Central session with a UUIDv7 owner lease, private
-- workspace binding and ten-minute unfollowed lifetime. Keeping survives restart.
-- Kept and disposed rows retain request receipts for idempotent replay.
-- The provider identity cannot reference provider_session_records by foreign key.
-- reserve_side_binding hides the child before register_opening creates its provider
-- record so a crash cannot expose it in ordinary inventory.
CREATE TABLE ephemeral_side_sessions (
    side_session_id TEXT PRIMARY KEY NOT NULL,
    request_id TEXT NOT NULL UNIQUE,
    lease_id TEXT NOT NULL UNIQUE,
    owner_person_id TEXT NOT NULL,
    parent_workspace_id TEXT,
    service_id TEXT NOT NULL,
    endpoint_id TEXT NOT NULL,
    parent_session_id TEXT NOT NULL,
    child_session_id TEXT NOT NULL,
    state TEXT NOT NULL,
    unfollowed_since_ms INTEGER,
    expires_at_ms INTEGER,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    keep_request_id TEXT,
    UNIQUE (service_id, endpoint_id, child_session_id)
);
CREATE INDEX ephemeral_side_sessions_expiring
    ON ephemeral_side_sessions(state, expires_at_ms)
    WHERE state = 'active' AND expires_at_ms IS NOT NULL;
CREATE INDEX ephemeral_side_sessions_by_parent
    ON ephemeral_side_sessions(service_id, endpoint_id, parent_session_id)
    WHERE state = 'active';
CREATE TABLE ephemeral_side_requests (
    request_id TEXT PRIMARY KEY NOT NULL,
    owner_person_id TEXT NOT NULL,
    side_session_id TEXT REFERENCES ephemeral_side_sessions(side_session_id),
    action TEXT NOT NULL,
    outcome_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX ephemeral_side_sessions_followed
    ON ephemeral_side_sessions(state, unfollowed_since_ms)
    WHERE state = 'active' AND unfollowed_since_ms IS NULL;
CREATE INDEX ephemeral_side_sessions_keeping
    ON ephemeral_side_sessions(state, updated_at) WHERE state = 'keeping';
CREATE INDEX ephemeral_side_requests_by_keep
    ON ephemeral_side_requests(side_session_id) WHERE action = 'keep';
