CREATE TABLE machine_handoff_keys (
    key_id TEXT PRIMARY KEY NOT NULL,
    organization_id TEXT NOT NULL,
    machine_id TEXT NOT NULL,
    enrollment_id TEXT NOT NULL,
    kid TEXT NOT NULL,
    ml_dsa_65_public_key_b64 TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (organization_id, machine_id, enrollment_id)
);
CREATE INDEX idx_machine_handoff_keys_latest
    ON machine_handoff_keys (organization_id, machine_id, created_at DESC);

CREATE TABLE machine_harness_snapshots (
    snapshot_id TEXT PRIMARY KEY NOT NULL,
    organization_id TEXT NOT NULL,
    machine_id TEXT NOT NULL,
    enrollment_id TEXT NOT NULL,
    router_run_id TEXT NOT NULL,
    harness TEXT NOT NULL,
    scope_key TEXT NOT NULL,
    owner_person_id TEXT,
    snapshot_revision INTEGER NOT NULL,
    observed_at_ms INTEGER NOT NULL,
    snapshot_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX idx_machine_harness_snapshots_org_machine
    ON machine_harness_snapshots (organization_id, machine_id, harness, scope_key);
CREATE INDEX idx_machine_harness_snapshots_org_owner
    ON machine_harness_snapshots (organization_id, owner_person_id, machine_id);

CREATE TABLE machine_onboarding_ceremonies (
    ceremony_id TEXT PRIMARY KEY NOT NULL,
    organization_id TEXT NOT NULL,
    machine_id TEXT NOT NULL,
    enrollment_id TEXT NOT NULL,
    owner_person_id TEXT NOT NULL,
    harness TEXT NOT NULL,
    method TEXT NOT NULL,
    target_profile_id TEXT,
    profile_label TEXT NOT NULL,
    state TEXT NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    -- Public challenge only. Clear device codes on every terminal transition.
    challenge_json TEXT,
    last_error_code TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX idx_machine_onboarding_active_single_flight
    ON machine_onboarding_ceremonies (organization_id, machine_id, harness)
    WHERE state IN ('pending_challenge', 'challenge_ready', 'envelope_relayed');
CREATE INDEX idx_machine_onboarding_expiry
    ON machine_onboarding_ceremonies (organization_id, state, expires_at_ms);

CREATE INDEX idx_login_machine_allowances_active_workspace_machine
    ON login_machine_allowances (workspace_id, machine_id)
    WHERE state = 'active';
