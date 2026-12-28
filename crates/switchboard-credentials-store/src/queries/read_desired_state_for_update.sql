SELECT desired_state, closed_at_ms, attachment_generation
FROM session_credentials
WHERE central_session_id = ?
