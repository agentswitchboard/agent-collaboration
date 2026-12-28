-- The Rex pane in which an admitted chat runs: one for each chat, and one chat for each pane. It
-- goes with the chat's credential, and when the chat is closed or archived. Saving keeps at most
-- 500 rows. A row is a claim: the Router checks pane and program again before each use.
CREATE TABLE rex_pane_bindings (
    binding_id TEXT PRIMARY KEY NOT NULL,
    agent_session_id TEXT NOT NULL
        REFERENCES session_credentials (agent_session_id) ON DELETE CASCADE,
    machine_id TEXT NOT NULL,
    agent_program TEXT NOT NULL,
    rex_server TEXT NOT NULL,
    rex_block_id TEXT NOT NULL,
    rex_session_id TEXT NOT NULL,
    rex_instance_id TEXT NOT NULL,
    program_pid INTEGER NOT NULL,
    program_started_at_ms INTEGER NOT NULL,
    program_name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE UNIQUE INDEX rex_pane_bindings_session_idx
    ON rex_pane_bindings (agent_session_id);

CREATE UNIQUE INDEX rex_pane_bindings_pane_idx
    ON rex_pane_bindings (rex_server, rex_block_id);

CREATE INDEX rex_pane_bindings_age_idx
    ON rex_pane_bindings (updated_at, binding_id);
