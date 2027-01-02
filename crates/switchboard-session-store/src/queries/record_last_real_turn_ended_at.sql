UPDATE provider_session_records
SET last_real_turn_ended_at_ms = ?1, warm_last_turn_ended_at_ms = ?1,
    warm_pings_sent = 0, warm_stopped_reason = NULL
WHERE target_service_id = ?2 AND target_endpoint_id = ?3 AND target_session_id = ?4
  AND desired_state = 'open' AND (registration_phase IS NULL OR registration_phase = 'registered')
  AND (last_real_turn_ended_at_ms IS NULL OR last_real_turn_ended_at_ms < ?1)
  AND (warm_last_turn_ended_at_ms IS NULL OR warm_last_turn_ended_at_ms <= ?1)
