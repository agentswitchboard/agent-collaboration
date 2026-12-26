UPDATE actor_machine_sessions SET session_state='ended', closed_at=NULL, settled_cause=?, settled_at=?, updated_at=?
WHERE central_session_id=? AND session_state IN ('active','closed','detached') AND attachment_generation=?
