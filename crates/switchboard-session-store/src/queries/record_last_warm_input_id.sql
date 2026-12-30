UPDATE provider_session_records
SET last_warm_input_id = ?
WHERE target_service_id = ? AND target_endpoint_id = ? AND target_session_id = ?
  AND desired_state = 'open' AND (registration_phase IS NULL OR registration_phase = 'registered')
