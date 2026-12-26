SELECT desired_state, closed_at_ms
FROM session_credentials
WHERE agent_session_id = ?
