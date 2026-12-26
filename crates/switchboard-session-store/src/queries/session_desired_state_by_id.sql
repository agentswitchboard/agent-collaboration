SELECT desired_state, closed_at_ms
FROM provider_session_records
WHERE target_session_id = ?
LIMIT 2
