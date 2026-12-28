SELECT desired_state, closed_at_ms, registration_phase
FROM provider_session_records
WHERE target_service_id = ? AND target_endpoint_id = ? AND target_session_id = ?
