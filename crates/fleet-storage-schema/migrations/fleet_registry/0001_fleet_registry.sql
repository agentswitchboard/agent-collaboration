-- Separate restore-domain fleet registry (D182 / MP2B-A2).
-- Lives in `<central root>/fleet_registry.sqlite` on Tokio and
-- `FleetRegistryObject` (`FLEET_REGISTRY`, name "global") on Cloudflare;
-- never inside an organization store.

-- Singleton monotonic write floor row (keyed by fixed singleton_slot = 'global').
CREATE TABLE kek_ledger_floor (
    id TEXT NOT NULL PRIMARY KEY,
    singleton_slot TEXT NOT NULL UNIQUE,
    write_floor_generation INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

-- Monotonic committed reservation counter per KEK generation (Q_KEK = 2^28).
CREATE TABLE kek_generation_reservations (
    id TEXT NOT NULL PRIMARY KEY,
    kek_generation INTEGER NOT NULL UNIQUE,
    reservations_committed INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

-- Fleet-wide canonical set of provisioned organization IDs (`stamped ⊆ organization_roster`).
-- `id` is the canonical lowercase hyphenated UUIDv7 OrganizationId (natural PK, indexed for keyset pagination).
CREATE TABLE organization_roster (
    id TEXT NOT NULL PRIMARY KEY,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
