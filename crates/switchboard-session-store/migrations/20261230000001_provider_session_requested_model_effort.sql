-- Older sessions have no confirmed model or effort. Keep the provider's
-- default until a setting is explicitly confirmed.
ALTER TABLE provider_session_records ADD COLUMN requested_model TEXT;
ALTER TABLE provider_session_records ADD COLUMN requested_effort TEXT;
