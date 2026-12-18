CREATE TABLE pending_session_admissions (
    pending_admission_id TEXT PRIMARY KEY NOT NULL,
    approval_id TEXT NOT NULL,
    agent_session_id TEXT NOT NULL,
    endpoint_service_id TEXT NOT NULL,
    endpoint_id TEXT NOT NULL,
    harness TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    machine_id TEXT NOT NULL,
    enrollment_id TEXT NOT NULL,
    organization_id TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX pending_session_admissions_by_approval
    ON pending_session_admissions (approval_id);
CREATE UNIQUE INDEX pending_session_admissions_by_session
    ON pending_session_admissions (agent_session_id, endpoint_service_id, endpoint_id);
