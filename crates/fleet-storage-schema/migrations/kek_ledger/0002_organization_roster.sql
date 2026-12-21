-- Provisioned organization roster in the separate-restore-domain KEK ledger
-- store (MP2B-A2). Additive migration preserving 0001_kek_ledger.sql history.

CREATE TABLE organization_roster (
    id TEXT NOT NULL PRIMARY KEY,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
