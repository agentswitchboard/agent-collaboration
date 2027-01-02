SELECT last_real_turn_ended_at_ms, warm_last_turn_ended_at_ms, warm_pings_sent, warm_stopped_reason
FROM provider_session_records
WHERE target_service_id = ?1 AND target_endpoint_id = ?2 AND target_session_id = ?3
  AND desired_state = 'open' AND (registration_phase IS NULL OR registration_phase = 'registered')
