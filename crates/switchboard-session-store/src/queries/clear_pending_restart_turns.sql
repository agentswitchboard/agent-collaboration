UPDATE provider_session_records
SET pending_restart_turn_id = NULL, pending_restart_input_id = NULL, pending_restart_recorded_at_ms = NULL
WHERE pending_restart_turn_id IS NOT NULL
