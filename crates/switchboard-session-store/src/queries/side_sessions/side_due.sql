SELECT service_id, endpoint_id, child_session_id
FROM ephemeral_side_sessions
WHERE state = 'active' AND expires_at_ms <= ?
ORDER BY expires_at_ms LIMIT 64
