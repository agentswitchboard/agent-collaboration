ALTER TABLE provider_session_records ADD COLUMN registration_phase TEXT;
ALTER TABLE provider_session_records ADD COLUMN registration_attachment_json TEXT;
ALTER TABLE provider_session_records ADD COLUMN registration_launch_json TEXT;
ALTER TABLE provider_session_records ADD COLUMN central_session_id TEXT;
ALTER TABLE provider_session_records ADD COLUMN central_secret_sealed BLOB;
ALTER TABLE provider_session_records ADD COLUMN central_settlement_json TEXT;

CREATE UNIQUE INDEX provider_session_managed_agent_id
    ON provider_session_records (target_session_id)
    WHERE registration_phase IS NOT NULL;

CREATE UNIQUE INDEX provider_session_central_id
    ON provider_session_records (central_session_id)
    WHERE central_session_id IS NOT NULL;
