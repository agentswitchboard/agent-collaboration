UPDATE provider_session_records
SET empty_unprompted = 0, last_real_turn_ended_at_ms = ?
WHERE target_service_id = ? AND target_endpoint_id = ? AND target_session_id = ?
  AND desired_state = 'open' AND (registration_phase IS NULL OR registration_phase = 'registered')
