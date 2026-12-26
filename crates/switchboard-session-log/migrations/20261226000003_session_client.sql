CREATE INDEX session_headers_by_workspace
ON session_headers (workspace_id, updated_at DESC, session_log_id DESC);

CREATE TABLE session_attachments (
    attachment_id TEXT PRIMARY KEY NOT NULL,
    session_log_id TEXT NOT NULL REFERENCES session_headers(session_log_id),
    upload_request_id TEXT NOT NULL,
    sender_person_id TEXT NOT NULL,
    media_type TEXT NOT NULL,
    name TEXT NOT NULL,
    raw_bytes INTEGER NOT NULL,
    raw_sha512 BLOB NOT NULL,
    encoded_len INTEGER NOT NULL,
    encoded_sha256 TEXT NOT NULL,
    body BLOB NOT NULL,
    claimed_by_request_id TEXT,
    expires_at_ms INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE(session_log_id, upload_request_id)
);
CREATE INDEX session_attachment_expiry ON session_attachments(expires_at_ms) WHERE expires_at_ms IS NOT NULL;
CREATE INDEX session_attachment_claim ON session_attachments(session_log_id, claimed_by_request_id);
CREATE INDEX session_attachment_budget ON session_attachments(session_log_id, raw_bytes);
