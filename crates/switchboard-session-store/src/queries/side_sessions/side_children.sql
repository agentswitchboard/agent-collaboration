SELECT service_id, endpoint_id, child_session_id
FROM ephemeral_side_sessions
WHERE state = 'active' AND service_id = ? AND endpoint_id = ? AND parent_session_id = ?
LIMIT 64
