CREATE TABLE account_profiles (
    id TEXT PRIMARY KEY NOT NULL,
    harness TEXT NOT NULL,
    label TEXT NOT NULL,
    home_kind TEXT NOT NULL,
    credential_class TEXT NOT NULL,
    owner_person_id TEXT,
    organization_id TEXT,
    workspace_id TEXT,
    admin_status TEXT NOT NULL,
    weekly_quota_floor_bps INTEGER,
    principal_slot_id TEXT,
    local_principal_digest TEXT,
    principal_display TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (harness, label)
) STRICT;

CREATE TABLE quota_run_rate_observations (
    id TEXT PRIMARY KEY NOT NULL,
    profile_id TEXT NOT NULL REFERENCES account_profiles(id) ON DELETE CASCADE,
    window_minutes INTEGER NOT NULL,
    reset_at_ms INTEGER NOT NULL,
    remaining_bps INTEGER NOT NULL,
    observed_at_ms INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

CREATE INDEX quota_by_profile_window_time
    ON quota_run_rate_observations(profile_id, window_minutes, observed_at_ms);

CREATE TABLE profile_extension_projections (
    id TEXT PRIMARY KEY NOT NULL,
    profile_id TEXT NOT NULL REFERENCES account_profiles(id) ON DELETE CASCADE,
    bundle_revision INTEGER NOT NULL,
    state TEXT NOT NULL,
    applied_digest TEXT,
    error_code TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (profile_id, bundle_revision)
) STRICT;
