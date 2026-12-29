-- Older operations carry no proof of who may recover a reply.
ALTER TABLE provider_operations ADD COLUMN caller_central_session_id TEXT;
ALTER TABLE provider_operations ADD COLUMN turn_id TEXT;
ALTER TABLE provider_operations ADD COLUMN history_id TEXT;

CREATE TABLE ephemeral_side_forks (
    fork_id TEXT PRIMARY KEY NOT NULL,
    service_id TEXT NOT NULL,
    endpoint_id TEXT NOT NULL,
    harness_session_id TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (service_id, endpoint_id, harness_session_id)
);
CREATE INDEX ephemeral_side_forks_by_endpoint
    ON ephemeral_side_forks (service_id, endpoint_id, created_at);
