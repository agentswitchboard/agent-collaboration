-- Keep the last settled attachment after its credential is retired.
ALTER TABLE provider_session_records ADD COLUMN attachment_generation INTEGER;
