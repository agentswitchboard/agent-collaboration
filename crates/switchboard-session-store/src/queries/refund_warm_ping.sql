UPDATE provider_session_records
SET warm_last_turn_ended_at_ms = ?4, warm_pings_sent = ?5, warm_stopped_reason = ?6
WHERE target_service_id = ?1 AND target_endpoint_id = ?2 AND target_session_id = ?3
  AND desired_state = 'open' AND (registration_phase IS NULL OR registration_phase = 'registered')
  AND last_warm_input_id = ?7 AND last_real_turn_ended_at_ms IS ?8 AND warm_pings_sent = ?9
