CREATE TABLE daemon_peer_generation (
    id TEXT PRIMARY KEY NOT NULL,
    machine_id TEXT NOT NULL UNIQUE,
    serving_generation INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
