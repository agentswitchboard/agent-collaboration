-- One row per person link bearer an organization has admitted. The bearer's
-- UUIDv7 `jti` is the key, so a second upgrade with the same bearer is refused
-- at insert. `expires_at` is the bearer's own `exp` in Unix milliseconds: from
-- then on no copy of it verifies, so the row may be pruned. `created_at` and
-- `updated_at` are Unix milliseconds on the organization's clock.
CREATE TABLE login_used_client_link_jtis (
    jti TEXT PRIMARY KEY NOT NULL,
    expires_at INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX login_used_client_link_jtis_expiry ON login_used_client_link_jtis(expires_at);
