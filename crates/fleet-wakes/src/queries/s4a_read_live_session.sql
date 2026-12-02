SELECT central_session_id
FROM actor_machine_sessions
WHERE machine_id = ?1 AND agent_session_id = ?2 AND session_state = 'active';
