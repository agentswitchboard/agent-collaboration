ALTER TABLE provider_session_records ADD COLUMN last_real_turn_ended_at_ms INTEGER;
ALTER TABLE provider_session_records ADD COLUMN last_warm_input_id TEXT;
ALTER TABLE provider_session_records ADD COLUMN pending_restart_turn_id TEXT;
ALTER TABLE provider_session_records ADD COLUMN pending_restart_input_id TEXT;
ALTER TABLE provider_session_records ADD COLUMN pending_restart_recorded_at_ms INTEGER;
CREATE INDEX provider_session_records_pending_restart
    ON provider_session_records (pending_restart_turn_id)
    WHERE pending_restart_turn_id IS NOT NULL;
