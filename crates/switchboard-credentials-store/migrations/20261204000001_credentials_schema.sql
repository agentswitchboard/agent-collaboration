CREATE TABLE machine_identity (
    machine_id TEXT PRIMARY KEY NOT NULL,
    enrollment_generation INTEGER NOT NULL DEFAULT 0,
    enrollment_json TEXT,
    enrollment_sealed BLOB,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE UNIQUE INDEX machine_identity_singleton ON machine_identity ((1));

CREATE TABLE session_credentials (
    central_session_id TEXT PRIMARY KEY NOT NULL,
    machine_id TEXT NOT NULL,
    organization_id TEXT NOT NULL,
    enrollment_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    agent_program TEXT NOT NULL,
    endpoint_service_id TEXT NOT NULL,
    endpoint_id TEXT NOT NULL,
    agent_session_id TEXT NOT NULL,
    secret_sealed BLOB NOT NULL,
    attachment_generation INTEGER NOT NULL DEFAULT 1,
    secret_generation INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE UNIQUE INDEX session_credentials_address_idx
    ON session_credentials (agent_session_id);

CREATE INDEX session_credentials_endpoint_idx
    ON session_credentials (endpoint_service_id, endpoint_id, agent_session_id);

CREATE INDEX session_credentials_enrollment_idx
    ON session_credentials (machine_id, enrollment_id);
