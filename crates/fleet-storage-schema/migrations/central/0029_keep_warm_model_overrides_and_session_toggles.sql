-- Prompt-cache keep-warm amendment (initiative/D99): model-specific overrides
-- and each session's own on/off toggle. keep_warm_overrides keeps the
-- harness-wide rows unchanged.

-- A model-specific override for the organization, one workspace or one
-- machine: at its scope it takes precedence over that scope's harness-wide
-- row. model_key is the trimmed, lower-case, non-empty model id. scope_kind
-- ('org' | 'workspace' | 'machine'), harness_kind and model_key are validated
-- by Rust types, and every_minutes and for_hours are set exactly when enabled
-- is 1, inside the bounds Rust enforces (AGENTS.md).
CREATE TABLE keep_warm_model_overrides (
    override_id TEXT PRIMARY KEY NOT NULL,
    scope_kind TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    harness_kind TEXT NOT NULL,
    model_key TEXT NOT NULL,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    every_minutes INTEGER,
    for_hours INTEGER,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (scope_kind, scope_id, harness_kind, model_key)
);

-- A session's own keep-warm switch. No row means on. Turning it off pauses
-- the inherited policy without changing it; it never turns on a policy the
-- owner or the compiled default disabled. The key is the session's own
-- UUIDv7 Central id, one row per session.
CREATE TABLE keep_warm_session_toggles (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES actor_machine_sessions(central_session_id),
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
