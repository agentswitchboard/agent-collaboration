-- Sessions are registered once, after their agent named them (sessions/DEL-16,
-- D57, D95-D98, D103 Option B). The new system starts on an empty store, so
-- the reservation-era session tables are replaced, not rebuilt in place.
-- access_actor_identities stays until sessions/DEL-03 (D96).
DROP TABLE actor_delegates;
DROP TABLE actor_sessions;

-- One row per registered session, keyed by central's id for ever. Its address
-- (machine_id, agent_session_id), enrollment and launch facts never change.
-- session_kind, creator_kind, secret_binding_state, session_state and
-- settled_cause are validated by Rust enums when written and read (AGENTS.md).
CREATE TABLE actor_machine_sessions (
    central_session_id TEXT PRIMARY KEY NOT NULL REFERENCES actor_identities(actor_id),
    machine_id TEXT NOT NULL,
    enrollment_id TEXT NOT NULL,
    agent_session_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    agent_program TEXT NOT NULL,
    session_kind TEXT NOT NULL,
    creator_kind TEXT NOT NULL,
    creator_actor_id TEXT REFERENCES actor_machine_sessions(central_session_id),
    secret_hash TEXT NOT NULL,
    secret_binding_state TEXT NOT NULL,
    session_state TEXT NOT NULL,
    registered_at TEXT NOT NULL,
    settled_cause TEXT,
    settled_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE UNIQUE INDEX actor_machine_sessions_address
    ON actor_machine_sessions (machine_id, agent_session_id);
CREATE INDEX actor_machine_sessions_by_machine_registered
    ON actor_machine_sessions (machine_id, registered_at DESC, central_session_id DESC);
CREATE INDEX actor_machine_sessions_by_registered
    ON actor_machine_sessions (registered_at DESC, central_session_id DESC);
CREATE INDEX actor_machine_sessions_active_by_enrollment
    ON actor_machine_sessions (enrollment_id, central_session_id) WHERE session_state = 'active';
CREATE INDEX actor_machine_sessions_ended_since
    ON actor_machine_sessions (machine_id, settled_at, central_session_id)
    WHERE session_state = 'ended';

-- A delegate's one parent, recorded when the delegate registers.
CREATE TABLE actor_delegates (
    delegate_session_id TEXT PRIMARY KEY NOT NULL
        REFERENCES actor_machine_sessions(central_session_id),
    parent_session_id TEXT NOT NULL REFERENCES actor_machine_sessions(central_session_id),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

-- Two workspaces that agreed to work together (D97). The pair is stored once,
-- with workspace_a_id < workspace_b_id, an order Rust enforces; state follows
-- workspace-collaboration/D1, 'proposed' | 'active' | 'revoked', validated in
-- Rust. Only 'active' lets a delegate cross between the two.
CREATE TABLE workspace_collaborations (
    collaboration_id TEXT PRIMARY KEY NOT NULL,
    workspace_a_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    workspace_b_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    state TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (workspace_a_id, workspace_b_id)
);
