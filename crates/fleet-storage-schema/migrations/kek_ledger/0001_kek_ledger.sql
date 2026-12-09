-- Separate restore-domain KEK ledger (pq/DEL-01, Track 1 §4.6).
-- Lives in `<central root>/kek_ledger.sqlite` on Tokio and `KekLedgerObject`
-- (`KEK_LEDGER`, name "global") on Cloudflare; never inside an org store.

-- Singleton monotonic write floor row (keyed by fixed singleton_slot = 'global').
CREATE TABLE kek_ledger_floor (
    id TEXT PRIMARY KEY,
    singleton_slot TEXT NOT NULL UNIQUE,
    write_floor_generation INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

-- Monotonic committed reservation counter per KEK generation (Q_KEK = 2^28).
CREATE TABLE kek_generation_reservations (
    id TEXT PRIMARY KEY,
    kek_generation INTEGER NOT NULL UNIQUE,
    reservations_committed INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
