CREATE TABLE antigravity_accounts (
    account_id TEXT NOT NULL PRIMARY KEY,
    label TEXT NOT NULL UNIQUE,
    profile_home TEXT NOT NULL UNIQUE,
    principal_key TEXT NOT NULL UNIQUE,
    principal_redacted TEXT NOT NULL,
    auth_state TEXT NOT NULL,
    auth_revision INTEGER NOT NULL,
    reauth_attempt_id TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
