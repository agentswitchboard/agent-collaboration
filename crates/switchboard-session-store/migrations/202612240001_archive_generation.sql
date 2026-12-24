-- Keep the last settled attachment after its credential is retired.
ALTER TABLE provider_session_records ADD COLUMN attachment_generation INTEGER;
CREATE INDEX provider_session_by_agent_id ON provider_session_records (target_session_id);
