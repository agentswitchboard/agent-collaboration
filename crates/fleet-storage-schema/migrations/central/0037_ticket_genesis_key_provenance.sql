-- Only the initial organization stamp creates provenance. The organization
-- UUIDv7 is also the row id. Rust checks the slot and status/key pairing.
CREATE TABLE ticket_signing_genesis_state (
    id TEXT PRIMARY KEY,
    singleton_slot TEXT NOT NULL UNIQUE,
    organization_id TEXT NOT NULL,
    status TEXT NOT NULL,
    genesis_kid TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
) STRICT;

CREATE INDEX idx_ticket_signing_keys_org_purpose_lifecycle
    ON ticket_signing_keys (organization_id, key_purpose, lifecycle);
