-- Workspace Bot cutover (M2 Slice 1b, delta to workspace-collaboration/DEL-02):
-- Rename the single-home Workspace Bot tables and explicitly bot-named indexes
-- while preserving all primary keys, foreign keys, and key columns.
-- Production starts on a fresh Central store; 0001..0026 remain byte-identical.

DROP INDEX actor_switchboard_bots_by_workspace;
DROP INDEX switchboard_bot_internal_sessions_by_bot;
DROP INDEX switchboard_bot_approval_requests_by_bot;

ALTER TABLE actor_switchboard_bots RENAME TO actor_workspace_bots;
ALTER TABLE switchboard_bot_internal_sessions RENAME TO workspace_bot_internal_sessions;
ALTER TABLE switchboard_bot_approval_requests RENAME TO workspace_bot_approval_requests;

CREATE INDEX actor_workspace_bots_by_workspace
    ON actor_workspace_bots (workspace_id, bot_id);

CREATE INDEX workspace_bot_internal_sessions_by_bot
    ON workspace_bot_internal_sessions (bot_id, bot_session_id);

CREATE INDEX workspace_bot_approval_requests_by_bot
    ON workspace_bot_approval_requests (bot_id, approval_request_id);

-- Portable Central sessions & dynamic routing (M2 Slice 1b, D111 Option A):
-- Separate immutable launch facts from mutable current attachment on
-- actor_machine_sessions, enforce lifetime physical-address ownership,
-- persist owner-authorized single-use reattachment authorizations, and
-- key durable work by stable Central session identity.

DROP INDEX actor_machine_sessions_address;
DROP INDEX actor_machine_sessions_by_machine_registered;
DROP INDEX actor_machine_sessions_active_by_enrollment;
DROP INDEX actor_machine_sessions_ended_since;

ALTER TABLE actor_machine_sessions RENAME COLUMN machine_id TO launch_machine_id;
ALTER TABLE actor_machine_sessions RENAME COLUMN enrollment_id TO launch_enrollment_id;
ALTER TABLE actor_machine_sessions RENAME COLUMN agent_session_id TO launch_agent_session_id;

ALTER TABLE actor_machine_sessions ADD COLUMN current_machine_id TEXT NOT NULL DEFAULT '';
ALTER TABLE actor_machine_sessions ADD COLUMN current_enrollment_id TEXT NOT NULL DEFAULT '';
ALTER TABLE actor_machine_sessions ADD COLUMN current_agent_session_id TEXT NOT NULL DEFAULT '';
ALTER TABLE actor_machine_sessions ADD COLUMN attachment_generation INTEGER NOT NULL DEFAULT 1;

CREATE UNIQUE INDEX actor_machine_sessions_current_address
    ON actor_machine_sessions (current_machine_id, current_agent_session_id);
CREATE INDEX actor_machine_sessions_by_machine_registered
    ON actor_machine_sessions (current_machine_id, registered_at DESC, central_session_id DESC);
CREATE INDEX actor_machine_sessions_active_by_enrollment
    ON actor_machine_sessions (current_enrollment_id, central_session_id)
    WHERE session_state = 'active';
CREATE INDEX actor_machine_sessions_ended_since
    ON actor_machine_sessions (current_machine_id, settled_at, central_session_id)
    WHERE session_state = 'ended';

-- Lifetime physical-address ownership (sessions/R4): keyed by UUIDv7, unique
-- per (machine_id, agent_session_id), referencing the owning stable session.
-- The same owner may return to an address (A -> B -> A); another identity cannot.
CREATE TABLE actor_session_address_claims (
    claim_id TEXT PRIMARY KEY NOT NULL,
    central_session_id TEXT NOT NULL REFERENCES actor_machine_sessions(central_session_id),
    machine_id TEXT NOT NULL,
    agent_session_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE UNIQUE INDEX actor_session_address_claims_address
    ON actor_session_address_claims (machine_id, agent_session_id);
CREATE INDEX actor_session_address_claims_session
    ON actor_session_address_claims (central_session_id, claim_id);

-- Scoped, single-use Owner reattachment authorizations (D111 Option A).
-- state is 'issued' | 'consumed', validated in Rust (AGENTS.md).
-- Persists only authorization metadata; never stores a session secret.
CREATE TABLE actor_session_reattachment_authorizations (
    authorization_id TEXT PRIMARY KEY NOT NULL,
    operation_id TEXT NOT NULL,
    central_session_id TEXT NOT NULL REFERENCES actor_machine_sessions(central_session_id),
    target_machine_id TEXT NOT NULL,
    target_enrollment_id TEXT NOT NULL,
    target_agent_session_id TEXT NOT NULL,
    expected_attachment_generation INTEGER NOT NULL,
    authorized_by_person_id TEXT NOT NULL,
    organization_revision INTEGER NOT NULL,
    person_revision INTEGER NOT NULL,
    valid_until_ms INTEGER NOT NULL,
    state TEXT NOT NULL,
    consumed_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE UNIQUE INDEX actor_session_reattachment_authorizations_operation
    ON actor_session_reattachment_authorizations (operation_id);
CREATE INDEX actor_session_reattachment_authorizations_session
    ON actor_session_reattachment_authorizations (central_session_id, authorization_id);

-- Durable targeting by stable Central session identity across mail, wakes,
-- schedules, schedule runs, and parent approval destinations.
ALTER TABLE mail_messages
    ADD COLUMN target_central_session_id TEXT;
CREATE INDEX messages_queued_by_central_session
    ON mail_messages (target_central_session_id, message_id)
    WHERE state = 'queued' AND target_central_session_id IS NOT NULL;

ALTER TABLE automation_wakes
    ADD COLUMN target_central_session_id TEXT;
DROP INDEX s4a_wake_slot;
CREATE UNIQUE INDEX s4a_wake_slot_session
    ON automation_wakes (target_central_session_id)
    WHERE wake_kind = 's4a' AND state IN ('active', 'paused') AND target_central_session_id IS NOT NULL;
CREATE INDEX s4a_wakes_by_central_session
    ON automation_wakes (target_central_session_id, wake_id)
    WHERE wake_kind = 's4a' AND target_central_session_id IS NOT NULL;

ALTER TABLE automation_schedules
    ADD COLUMN target_central_session_id TEXT;
DROP INDEX s4b_schedule_own_thread;
CREATE UNIQUE INDEX s4b_schedule_own_thread_session
    ON automation_schedules (target_central_session_id)
    WHERE schedule_kind = 's4b' AND ownership = 'ownThread' AND target_central_session_id IS NOT NULL;
CREATE UNIQUE INDEX s4b_schedule_own_thread_address
    ON automation_schedules (target_machine_id, target_session_id)
    WHERE schedule_kind = 's4b' AND ownership = 'ownThread' AND target_central_session_id IS NULL;
CREATE INDEX s4b_schedules_by_central_session
    ON automation_schedules (target_central_session_id, automation_id)
    WHERE schedule_kind = 's4b' AND target_central_session_id IS NOT NULL;

ALTER TABLE automation_schedule_runs
    ADD COLUMN target_central_session_id TEXT;
ALTER TABLE automation_schedule_runs ADD COLUMN dispatched_machine_id TEXT;
ALTER TABLE automation_schedule_runs ADD COLUMN dispatched_agent_session_id TEXT;
ALTER TABLE automation_schedule_runs ADD COLUMN dispatched_enrollment_id TEXT;
ALTER TABLE automation_schedule_runs ADD COLUMN dispatched_attachment_generation INTEGER;
CREATE INDEX s4b_runs_by_central_session
    ON automation_schedule_runs (target_central_session_id, run_id)
    WHERE target_central_session_id IS NOT NULL;

CREATE INDEX approval_destinations_parent_session_id
    ON approval_request_destinations (
        organization_id, session_id, request_id, approval_row_id, session_machine_id, session_enrollment_id
    )
    WHERE destination_kind = 'parent_session';
CREATE INDEX approval_destinations_waiting_parent_session
    ON approval_request_destinations (organization_id, session_id, approval_destination_id)
    WHERE destination_kind = 'parent_session';
