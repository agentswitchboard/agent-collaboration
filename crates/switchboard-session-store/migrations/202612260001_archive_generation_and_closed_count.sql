-- Keep the last settled attachment after its credential is retired.
ALTER TABLE provider_session_records ADD COLUMN attachment_generation INTEGER;
-- A close followed by a reopen must remain visible to the local queue owner.
ALTER TABLE provider_session_records ADD COLUMN closed_count INTEGER NOT NULL DEFAULT 0;
