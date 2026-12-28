UPDATE actor_machine_sessions
SET current_machine_id=?, current_enrollment_id=?, current_agent_session_id=?, attachment_generation=?, title_seq=0, secret_hash=?, secret_binding_state='unconfirmed', session_state=CASE WHEN closed_at IS NULL THEN 'active' ELSE 'closed' END, updated_at=?
WHERE central_session_id=? AND session_state IN ('active', 'closed', 'detached') AND attachment_generation=?
