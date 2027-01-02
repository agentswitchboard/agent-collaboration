-- NULL progress identifies sessions recorded before ping budgets.
ALTER TABLE provider_session_records ADD COLUMN warm_last_turn_ended_at_ms INTEGER;
ALTER TABLE provider_session_records ADD COLUMN warm_pings_sent INTEGER;
ALTER TABLE provider_session_records ADD COLUMN warm_stopped_reason TEXT;
