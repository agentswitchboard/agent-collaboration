SELECT target_service_id, target_endpoint_id, target_session_id,
       pending_restart_turn_id, pending_restart_input_id, pending_restart_recorded_at_ms
FROM provider_session_records
WHERE pending_restart_turn_id IS NOT NULL
