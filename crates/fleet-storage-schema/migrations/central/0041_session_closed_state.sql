-- Closed sessions retain their attachment and secret. Existing open,
-- detached and ended sessions have no close time.
ALTER TABLE actor_machine_sessions ADD COLUMN closed_at TEXT;

CREATE INDEX actor_machine_sessions_closed_by_enrollment
    ON actor_machine_sessions (current_enrollment_id, central_session_id)
    WHERE session_state = 'closed';

CREATE INDEX actor_machine_sessions_closed_by_machine
    ON actor_machine_sessions (current_machine_id, closed_at, central_session_id)
    WHERE session_state = 'closed';
