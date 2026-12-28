UPDATE actor_machine_sessions SET session_state='active', closed_at=NULL, updated_at=?
WHERE central_session_id=? AND session_state='closed' AND attachment_generation=?
