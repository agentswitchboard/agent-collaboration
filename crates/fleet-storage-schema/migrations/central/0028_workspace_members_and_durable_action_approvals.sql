-- Human workspace membership and the shared durable Central action approval
-- envelope (workspace-collaboration/DEL-04, M2b; initiative/D92, D116, D119, D123).
-- 0001..0027 remain byte-identical. Every role, state, kind, reason, action,
-- origin and actor tag below is a closed Rust enum validated on every write and
-- read (AGENTS.md: no SQL enum CHECK constraints). Zero backfill: workspaces
-- created before 0028 stay closed to people until an Org Owner adopts each with
-- JoinWorkspaceAsOwner.

-- Central-owned workspace membership. role: 'workspace_manager' |
-- 'workspace_operator' | reserved 'workspace_member' (D123); state: 'active' |
-- 'removed'; added_via: 'creator' | 'invite' | 'join_request_approved' |
-- 'owner_self_join'. membership_generation starts at 1 and increments on every
-- removed -> active reactivation (1..=9007199254740991, decoded in Rust).
-- removed_at / removed_by_person_id are NULL iff state = 'active'.
CREATE TABLE workspace_members (
    membership_id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    person_id TEXT NOT NULL,
    role TEXT NOT NULL,
    state TEXT NOT NULL,
    membership_generation INTEGER NOT NULL,
    added_via TEXT NOT NULL,
    added_by_person_id TEXT NOT NULL,
    removed_at TEXT,
    removed_by_person_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE UNIQUE INDEX workspace_members_pair
    ON workspace_members (workspace_id, person_id);
CREATE INDEX workspace_members_by_workspace
    ON workspace_members (workspace_id, membership_id);
CREATE INDEX workspace_members_by_person
    ON workspace_members (person_id, workspace_id);

-- Append-only internal membership audit (never projected into org-wide change
-- records). action: 'created' | 'added' | 'role_updated' | 'removed' | 'left' |
-- 'owner_self_joined'; origin: 'creator' | 'invite' | 'join_request_approved' |
-- 'owner_self_join' | 'self_leave' | 'manager_action'.
CREATE TABLE workspace_member_events (
    event_id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    target_person_id TEXT NOT NULL,
    actor_person_id TEXT NOT NULL,
    action TEXT NOT NULL,
    prior_role TEXT,
    new_role TEXT,
    origin TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX workspace_member_events_by_workspace
    ON workspace_member_events (workspace_id, event_id DESC);

-- Shared Central-owned durable action approval envelope (D119), strictly
-- separate from live Mac-waiter approval_lifecycle_requests (R46). kind:
-- 'workspace_join' in 0028. state: 'pending' | 'approved' | 'declined' |
-- 'withdrawn' | 'expired' | 'superseded'. resolution_reason is NULL iff
-- pending. decided_by_person_id is non-NULL iff a manager decided ('approved'
-- or 'declined'); decided_at is non-NULL iff terminal. requester revisions pin
-- the requester's Sign-in floors at request time. detail_json holds the typed
-- kind payload (workspace_join: requested role and optional note).
CREATE TABLE durable_action_approvals (
    approval_id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    requester_person_id TEXT NOT NULL,
    requester_org_revision INTEGER NOT NULL,
    requester_person_revision INTEGER NOT NULL,
    state TEXT NOT NULL,
    resolution_reason TEXT,
    decided_by_person_id TEXT,
    decided_at TEXT,
    expires_at TEXT NOT NULL,
    detail_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX durable_action_approvals_by_workspace
    ON durable_action_approvals (workspace_id, kind, state, approval_id);
CREATE INDEX durable_action_approvals_by_requester
    ON durable_action_approvals (requester_person_id, kind, workspace_id, approval_id);
-- At most one pending workspace_join per requester and workspace.
CREATE UNIQUE INDEX durable_action_approvals_one_pending_workspace_join
    ON durable_action_approvals (workspace_id, requester_person_id)
    WHERE kind = 'workspace_join' AND state = 'pending';

-- Governance audit for join requests and org workspace settings. actor_kind:
-- 'person' | 'system_clock' (actor_person_id non-NULL iff 'person');
-- subject_kind: 'join_request' | 'org_workspace_settings' (join_request_id and
-- requester_person_id non-NULL iff 'join_request'); action: 'join_requested' |
-- 'join_approved' | 'join_declined' | 'join_withdrawn' | 'join_expired' |
-- 'join_superseded' | 'org_settings_updated'.
CREATE TABLE workspace_governance_events (
    event_id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    actor_kind TEXT NOT NULL,
    actor_person_id TEXT,
    subject_kind TEXT NOT NULL,
    join_request_id TEXT,
    requester_person_id TEXT,
    action TEXT NOT NULL,
    detail_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX workspace_governance_events_by_workspace
    ON workspace_governance_events (workspace_id, event_id DESC);

-- Durable Person creator for the existing creator discriminator ('operator' |
-- 'session' | 'person'). Existing 'operator' and 'session' rows keep NULL; a
-- 'person' row must carry the person (invalid combinations fail corrupt).
ALTER TABLE actor_machine_sessions
    ADD COLUMN created_by_person_id TEXT;

-- Monotonic allowance generation: every SetMachineWorkspaceAllowance state
-- transition increments it, fencing in-flight CreateSession grants (D8).
ALTER TABLE login_machine_allowances
    ADD COLUMN allowance_generation INTEGER NOT NULL DEFAULT 1;

-- Pin Owner reattachment authorizations to the issuer's membership_generation
-- so remove -> re-add cannot revive one. NULL on earlier rows fails closed.
ALTER TABLE actor_session_reattachment_authorizations
    ADD COLUMN authorized_membership_generation INTEGER;
