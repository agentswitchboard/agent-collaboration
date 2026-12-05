SELECT workspace_id
FROM actor_machine_sessions
WHERE current_machine_id = ?1 AND current_agent_session_id = ?2
