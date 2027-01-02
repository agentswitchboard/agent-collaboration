UPDATE provider_session_records
SET last_warm_input_id = ?4, warm_pings_sent = COALESCE(warm_pings_sent, 0) + 1,
    warm_last_turn_ended_at_ms = ?5, warm_stopped_reason = NULL
WHERE target_service_id = ?1 AND target_endpoint_id = ?2 AND target_session_id = ?3
  AND desired_state = 'open' AND (registration_phase IS NULL OR registration_phase = 'registered')
  AND last_real_turn_ended_at_ms IS ?6 AND COALESCE(warm_pings_sent, 0) = ?7
  AND warm_last_turn_ended_at_ms IS ?8 AND warm_stopped_reason IS NULL
