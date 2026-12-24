-- Immutable, single-use UUIDv7 receipt. redeemed_at is its only write time.
-- CentralObject is one SQLite database per organization, matching
-- login_used_client_link_jtis (0016) and mcp_* tables (0033).
CREATE TABLE mcp_connect_grant_redemptions (
    jti TEXT PRIMARY KEY NOT NULL,
    person_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    ceremony_id TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    redeemed_at TEXT NOT NULL
);
CREATE INDEX mcp_connect_grant_redemptions_expiry
    ON mcp_connect_grant_redemptions (expires_at);

-- One monotone floor per org store (`singleton_slot = 'org'`): a grant expiring
-- at or before `pruned_through` (Unix seconds) is refused even if its receipt
-- was pruned, so a clock that steps back cannot reopen a spent grant.
CREATE TABLE mcp_connect_grant_prune_watermark (
    id TEXT PRIMARY KEY,
    singleton_slot TEXT NOT NULL UNIQUE,
    pruned_through INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
