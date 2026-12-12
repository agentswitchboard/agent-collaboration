-- Immutable, single-use UUIDv7 receipt. redeemed_at is its only write time.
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
