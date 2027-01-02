ALTER TABLE provider_session_records ADD COLUMN switch_id TEXT;
ALTER TABLE provider_session_records ADD COLUMN switch_phase TEXT;
ALTER TABLE provider_session_records ADD COLUMN switch_target_profile_id TEXT;
ALTER TABLE provider_session_records ADD COLUMN switch_continuation_op_id TEXT;
ALTER TABLE provider_session_records ADD COLUMN switch_payload_json TEXT;

CREATE UNIQUE INDEX active_account_switches ON provider_session_records(switch_id)
    WHERE switch_id IS NOT NULL;

CREATE TABLE session_account_switch_receipts (
    receipt_id TEXT PRIMARY KEY NOT NULL,
    session_key TEXT NOT NULL,
    request_id TEXT NOT NULL,
    request_digest_sha512 TEXT NOT NULL,
    outcome_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (session_key, request_id)
);
