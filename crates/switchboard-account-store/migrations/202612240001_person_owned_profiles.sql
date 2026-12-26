-- Keep profile IDs and the quota history that references them. Device login
-- was the only authentication method when these profiles were first stored.
ALTER TABLE account_profiles ADD COLUMN auth_method TEXT NOT NULL DEFAULT 'oauth';
ALTER TABLE account_profiles DROP COLUMN home_kind;
ALTER TABLE account_profiles DROP COLUMN credential_class;

-- The shipped store had no projection writer. Each workspace now owns
-- one current projection per profile, independent of its bundle revision.
DROP TABLE profile_extension_projections;
CREATE TABLE profile_extension_projections (
    id TEXT PRIMARY KEY NOT NULL,
    profile_id TEXT NOT NULL REFERENCES account_profiles(id) ON DELETE CASCADE,
    workspace_id TEXT NOT NULL,
    bundle_revision INTEGER NOT NULL,
    state TEXT NOT NULL,
    applied_digest TEXT,
    error_code TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (profile_id, workspace_id)
) STRICT;
