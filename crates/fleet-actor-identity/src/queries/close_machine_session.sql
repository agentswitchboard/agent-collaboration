UPDATE actor_machine_sessions SET session_state='closed', closed_at=?, updated_at=?
WHERE central_session_id=? AND session_state='active' AND attachment_generation=?
