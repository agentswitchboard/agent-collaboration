-- First-class Switchboard bot actor subtype, isolated internal bot sessions, and
-- Switchboard-bot runtime approval provenance (workspace-collaboration/DEL-02, R3, M2, D2).
-- Zero SQL enum CHECK constraints: `harness_kind`, `bot_state`, `session_state`, `origin_kind`,
-- and `state` are decoded and validated strictly in Rust on both ingress and stored-row read.

CREATE TABLE actor_switchboard_bots (
    bot_id TEXT PRIMARY KEY NOT NULL REFERENCES actor_identities(actor_id),
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    display_name TEXT NOT NULL,
    harness_kind TEXT NOT NULL,
    bot_state TEXT NOT NULL,
    registered_by_person_id TEXT NOT NULL,
    revoked_by_person_id TEXT,
    revoked_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX actor_switchboard_bots_by_workspace
    ON actor_switchboard_bots (workspace_id, bot_id);

-- Internal sessions owned by a Switchboard bot. Strictly isolated from `actor_machine_sessions`
-- so bot internal runs never register as machine sessions or appear in machine SessionList.
CREATE TABLE switchboard_bot_internal_sessions (
    bot_session_id TEXT PRIMARY KEY NOT NULL,
    bot_id TEXT NOT NULL REFERENCES actor_switchboard_bots(bot_id),
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    session_state TEXT NOT NULL,
    started_at TEXT NOT NULL,
    ended_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX switchboard_bot_internal_sessions_by_bot
    ON switchboard_bot_internal_sessions (bot_id, bot_session_id);

-- Runtime approval requests raised by a Switchboard bot, recording explicit workspace-anchored
-- provenance (`origin_kind = 'switchboard_bot'`, `workspace_id NOT NULL`, `machine_id IS NULL`).
CREATE TABLE switchboard_bot_approval_requests (
    approval_request_id TEXT PRIMARY KEY NOT NULL,
    bot_id TEXT NOT NULL REFERENCES actor_switchboard_bots(bot_id),
    bot_session_id TEXT REFERENCES switchboard_bot_internal_sessions(bot_session_id),
    origin_kind TEXT NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    machine_id TEXT,
    summary TEXT NOT NULL,
    state TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX switchboard_bot_approval_requests_by_bot
    ON switchboard_bot_approval_requests (bot_id, approval_request_id);
CREATE INDEX switchboard_bot_approval_requests_by_workspace
    ON switchboard_bot_approval_requests (workspace_id, approval_request_id);
