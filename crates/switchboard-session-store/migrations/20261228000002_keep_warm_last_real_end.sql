ALTER TABLE provider_session_records ADD COLUMN last_real_turn_ended_at_ms INTEGER;
ALTER TABLE provider_session_records ADD COLUMN last_warm_input_id TEXT;
