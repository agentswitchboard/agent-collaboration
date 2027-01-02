ALTER TABLE actor_machine_sessions ADD COLUMN is_ephemeral INTEGER NOT NULL DEFAULT 0
    CHECK (is_ephemeral IN (0, 1));

-- Seek directly into visible rows before applying the cursor or page limit.
-- Keep the index names used by existing INDEXED BY queries during rollout.
DROP INDEX actor_machine_sessions_by_registered;
CREATE INDEX actor_machine_sessions_by_registered
    ON actor_machine_sessions (registered_at DESC, central_session_id DESC) WHERE is_ephemeral = 0;
DROP INDEX actor_machine_sessions_by_machine_registered;
CREATE INDEX actor_machine_sessions_by_machine_registered
    ON actor_machine_sessions (current_machine_id, is_ephemeral, registered_at DESC, central_session_id DESC);
DROP INDEX actor_machine_sessions_by_workspace_registered;
CREATE INDEX actor_machine_sessions_by_workspace_registered
    ON actor_machine_sessions (workspace_id, is_ephemeral, registered_at DESC, central_session_id DESC);
DROP INDEX actor_machine_sessions_by_workspace_machine_registered;
CREATE INDEX actor_machine_sessions_by_workspace_machine_registered
    ON actor_machine_sessions (workspace_id, current_machine_id, is_ephemeral, registered_at DESC, central_session_id DESC);
