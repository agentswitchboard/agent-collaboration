UPDATE actor_machine_sessions SET updated_at = updated_at
WHERE central_session_id=? AND session_state='active' AND secret_binding_state='confirmed' AND secret_hash=? AND current_machine_id=? AND current_enrollment_id=? AND current_agent_session_id=? AND attachment_generation=? AND workspace_id=?
