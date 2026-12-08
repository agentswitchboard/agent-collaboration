-- Central ML-DSA-65 ticket signing-key custody, org-store monotonic KEK commit
-- floor, and durable key-lifecycle revocation log (pq/DEL-01, Track 1 §4–§5).
-- 0001..0030 remain byte-identical. Enums and cross-field rules are validated
-- in Rust on ingress and stored-row decode; SQL CHECK covers booleans only.

-- One monotonic KEK commit floor row per org store (`singleton_slot = 'org'`).
CREATE TABLE org_kek_commit_floor (
    id TEXT PRIMARY KEY,
    singleton_slot TEXT NOT NULL UNIQUE,
    kek_commit_floor_generation INTEGER NOT NULL,
    needs_resweep INTEGER NOT NULL CHECK (needs_resweep IN (0, 1)),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

-- Org-scoped ML-DSA-65 ticket signing keys; wrapped_seed and kek_id are NULL
-- once retired or revoked (logical retirement in v1, Track 1 §4.1, §4.7).
CREATE TABLE ticket_signing_keys (
    id TEXT PRIMARY KEY,
    organization_id TEXT NOT NULL,
    key_purpose TEXT NOT NULL,
    algorithm TEXT NOT NULL,
    lifecycle TEXT NOT NULL,
    lifecycle_generation INTEGER NOT NULL,
    public_key BLOB NOT NULL,
    wrapped_seed BLOB,
    kek_id TEXT,
    last_issued_expires_at_ms INTEGER,
    staged_at_ms INTEGER NOT NULL,
    activated_at_ms INTEGER,
    graced_at_ms INTEGER,
    retired_at_ms INTEGER,
    revoked_at_ms INTEGER,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

-- Backs up the serialized-transaction single-Active-key-per-purpose invariant.
CREATE UNIQUE INDEX idx_ticket_signing_keys_one_active_per_purpose
    ON ticket_signing_keys (organization_id, key_purpose)
    WHERE lifecycle = 'active';

-- Durable org-scoped revocation and key-lifecycle log (Track 1 §5).
-- DEL-01 writes only key-lifecycle kinds; sessions/DEL-23 adds its own kinds
-- without a migration. `key_set_generation` is the latest key-lifecycle `seq`.
CREATE TABLE central_revocation_log (
    id TEXT PRIMARY KEY,
    seq INTEGER NOT NULL UNIQUE,
    event_kind TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
