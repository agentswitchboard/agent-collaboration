UPDATE actor_machine_sessions
SET session_state = 'ended', settled_cause = 'machine_revoked',
    settled_at = MAX(registered_at, ?), updated_at = ?
WHERE machine_id = ? AND enrollment_id = ? AND session_state = 'active'
