SELECT harness_session_id FROM ephemeral_side_forks
WHERE service_id = ? AND endpoint_id = ?
ORDER BY created_at ASC
