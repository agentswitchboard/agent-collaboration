ALTER TABLE provider_session_records ADD COLUMN parent_central_session_id TEXT;

-- Session targets are resolved before registration as well as after it.
CREATE INDEX provider_session_target_id ON provider_session_records (target_session_id);
