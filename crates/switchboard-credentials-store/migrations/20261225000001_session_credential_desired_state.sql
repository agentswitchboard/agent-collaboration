-- Interactive sessions have credentials but no provider record.
ALTER TABLE session_credentials ADD COLUMN desired_state TEXT NOT NULL DEFAULT 'open';
ALTER TABLE session_credentials ADD COLUMN closed_at_ms INTEGER;

CREATE INDEX session_credentials_closed_by_enrollment
    ON session_credentials (enrollment_id, central_session_id)
    WHERE desired_state = 'closed';
