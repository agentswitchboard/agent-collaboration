SELECT service_id, endpoint_id, child_session_id FROM ephemeral_side_sessions
WHERE state = 'keeping' ORDER BY updated_at
