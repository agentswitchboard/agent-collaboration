-- Track 2 Timed Approval Grant Leases strictly for System 1 provider_approval
-- (approval-leases/DEL-01, T-0264; approvals/D43, initiative/D139, AL-D1..AL-D5).
-- Completely disjoint from System 2 durable_action_approvals(kind = 'mcp_tool_call').
CREATE TABLE approval_grant_leases (
    approval_grant_lease_id TEXT NOT NULL PRIMARY KEY,
    organization_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    issuer_person_id TEXT NOT NULL,
    issuer_org_revision INTEGER NOT NULL,
    issuer_person_revision INTEGER NOT NULL,
    issuer_membership_generation INTEGER NOT NULL,
    issuer_workspace_auth_epoch INTEGER NOT NULL,
    target_kind TEXT NOT NULL,           -- Rust: 'top_session' | 'workspace_root'
    target_session_id TEXT,              -- Rust: non-NULL iff 'top_session'
    duration_preset TEXT NOT NULL,       -- Rust: '1h' | '8h' | '24h'
    duration_ms INTEGER NOT NULL,        -- Rust: exact preset ms
    granted_at_ms INTEGER NOT NULL,
    hard_expires_at_ms INTEGER NOT NULL, -- Immutable: granted_at_ms + duration_ms
    state TEXT NOT NULL,                 -- Rust: 'pending_activation' | 'active' | 'expired' | 'revoked' | 'target_ended'
    ended_at_ms INTEGER,                 -- Rust: NULL iff non-terminal
    ended_reason TEXT,                   -- Rust: NULL iff non-terminal
    erase_after_ms INTEGER,              -- Set to ended_at_ms + 7 days (604_800_000 ms) on terminal transition
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE UNIQUE INDEX approval_grant_leases_one_live_top_session
    ON approval_grant_leases (organization_id, workspace_id, target_session_id)
    WHERE target_kind = 'top_session' AND state IN ('pending_activation', 'active');

CREATE UNIQUE INDEX approval_grant_leases_one_live_workspace_root
    ON approval_grant_leases (organization_id, workspace_id)
    WHERE target_kind = 'workspace_root' AND state IN ('pending_activation', 'active');

CREATE INDEX approval_grant_leases_by_session
    ON approval_grant_leases (organization_id, target_session_id, approval_grant_lease_id)
    WHERE target_kind = 'top_session' AND state IN ('pending_activation', 'active');

CREATE INDEX approval_grant_leases_by_workspace
    ON approval_grant_leases (organization_id, workspace_id, state, approval_grant_lease_id);

CREATE INDEX approval_grant_leases_by_org_live
    ON approval_grant_leases (organization_id, state, hard_expires_at_ms, approval_grant_lease_id)
    WHERE state IN ('pending_activation', 'active');

CREATE INDEX approval_grant_leases_by_erase_after
    ON approval_grant_leases (erase_after_ms, approval_grant_lease_id)
    WHERE erase_after_ms IS NOT NULL;

CREATE TABLE approval_grant_lease_activations (
    activation_id TEXT NOT NULL PRIMARY KEY,
    approval_grant_lease_id TEXT NOT NULL REFERENCES approval_grant_leases(approval_grant_lease_id),
    organization_id TEXT NOT NULL,
    machine_id TEXT NOT NULL,
    enrollment_id TEXT NOT NULL,
    router_run_id TEXT NOT NULL,
    activation_state TEXT NOT NULL,      -- Rust: 'pending_arm' | 'armed' | 'expired' | 'cleared' | 'retired'
    armed_at_ms INTEGER,
    ended_at_ms INTEGER,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE UNIQUE INDEX approval_grant_lease_activations_run_pair
    ON approval_grant_lease_activations (approval_grant_lease_id, router_run_id);

CREATE INDEX approval_grant_lease_activations_by_run
    ON approval_grant_lease_activations (organization_id, router_run_id, activation_state, approval_grant_lease_id);

-- Locate active runs without reading retired activations for the same grant.
CREATE INDEX approval_grant_lease_activations_by_lease_state
    ON approval_grant_lease_activations (approval_grant_lease_id, activation_state);

DROP VIEW approval_request_expiry_due_rows;
CREATE VIEW approval_request_expiry_due_rows(
    due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm
) AS
WITH owner_timing AS (
    SELECT approval_row_id AS subject_key,
           CASE record_state WHEN 'waiting' THEN deadline_ms ELSE erase_after_ms END AS occurrence_ms, NULL AS cleanup_due_ms
    FROM approval_lifecycle_requests WHERE record_state IN ('waiting', 'ended')
    UNION ALL
    SELECT 'retired-run:' || runs.router_run_id,
           CAST(round(unixepoch(runs.retired_at, 'subsec') * 1000) AS INTEGER), marker_cleanup_due_ms
    FROM approval_router_runs AS runs
    WHERE runs.retired_at IS NOT NULL AND runs.marker_cleanup_due_ms IS NOT NULL AND EXISTS (
        SELECT 1 FROM approval_erased_requests AS marker
        WHERE marker.router_run_id = runs.router_run_id
    )
    UNION ALL
    SELECT 'ended-enrollment:' || router_run_id, enrollment_cleanup_ms, enrollment_cleanup_due_ms
    FROM approval_router_runs WHERE enrollment_cleanup_due_ms IS NOT NULL
    UNION ALL
    SELECT 'approval-lease:' || approval_grant_lease_id, hard_expires_at_ms, NULL
    FROM approval_grant_leases WHERE state IN ('pending_activation', 'active')
    UNION ALL
    SELECT 'approval-lease:' || approval_grant_lease_id, erase_after_ms, NULL
    FROM approval_grant_leases WHERE erase_after_ms IS NOT NULL
), source_attempt AS (
    SELECT 1 AS control_present, due_at_ms FROM engine_due_attempt_controls
    WHERE machine_kind = 'engine_source' AND subject_key = 'approval_request'
)
SELECT 'on_grid', 1, owner_timing.subject_key, owner_timing.occurrence_ms,
       CASE WHEN attempt.uses_subject_attempt = 1 THEN attempt.due_at_ms
            ELSE COALESCE(owner_timing.cleanup_due_ms, owner_timing.occurrence_ms + ((300000 - owner_timing.occurrence_ms % 300000) % 300000))
       END,
       source_attempt.control_present IS NULL
FROM owner_timing
LEFT JOIN engine_due_attempt_controls AS attempt
    ON attempt.machine_kind = 'approval_request' AND attempt.subject_key = owner_timing.subject_key
LEFT JOIN source_attempt ON 1
WHERE COALESCE(attempt.retired, 0) = 0
UNION ALL
SELECT 'on_grid', 0, NULL, NULL, due_at_ms, 1 FROM source_attempt;
