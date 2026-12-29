UPDATE provider_session_records
SET pending_restart_turn_id = ?, pending_restart_input_id = ?, pending_restart_recorded_at_ms = ?
WHERE target_service_id = ? AND target_endpoint_id = ? AND target_session_id = ?
  AND desired_state = 'open' AND (registration_phase IS NULL OR registration_phase = 'registered')
