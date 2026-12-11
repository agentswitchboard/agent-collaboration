-- The non-secret MCP control plane inside CentralObject (switchboard-mcp-portal
-- DEL-MP-1a; M1, D8, D10-D15). 0001..0032 remain byte-identical; this applies
-- to an empty store only (AGENTS.md clean start: zero old-data migration). Every
-- kind, state, mode and union tag below is a closed Rust enum decoded on every
-- write and read (AGENTS.md: no SQL enum CHECK constraints). No column holds an
-- upstream token, refresh token, API key or client secret (D4): Vault owns them.

-- System 2 approvals gain the mcp_tool_call kind (D11, Stage 2 M4c). A
-- Workspace Bot caller has no person, so the requester and its Sign-in floor
-- pins become nullable; join and session readers keep refusing a NULL requester
-- as corrupt. Rebuilt in place: the store this applies to is empty.
DROP TABLE durable_action_approvals;

CREATE TABLE durable_action_approvals (
    approval_id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    requester_person_id TEXT,
    requester_org_revision INTEGER,
    requester_person_revision INTEGER,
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
CREATE UNIQUE INDEX durable_action_approvals_one_pending_workspace_join
    ON durable_action_approvals (workspace_id, requester_person_id)
    WHERE kind = 'workspace_join' AND state = 'pending';

-- E2 External Connector. scope_kind: 'org' | 'personal' | 'workspace_private';
-- owner_person_id is non-NULL iff 'personal', workspace_id non-NULL iff
-- 'workspace_private'. backend_kind: 'remote_mcp' | 'saas_api'. auth_mode:
-- 'no_auth' | 'oauth2_mcp_dcr' | 'oauth2_cimd' | 'oauth2_platform_app' |
-- 'oauth2_org_byo_app' | 'api_key'. org_hard_ceiling_mode: NULL or 'allow' |
-- 'ask' | 'deny'. tool_descriptors_json holds the reviewed upstream tools, each
-- with its own schema_revision; tool_schema_revision and catalog_revision bump
-- together on any tool change. state: 'registered' | 'disabled' | 'removed'.
CREATE TABLE mcp_connector_catalog (
    connector_id TEXT PRIMARY KEY NOT NULL,
    scope_kind TEXT NOT NULL,
    owner_person_id TEXT,
    workspace_id TEXT REFERENCES directory_workspaces(workspace_id),
    display_name TEXT NOT NULL,
    endpoint_url TEXT NOT NULL,
    backend_kind TEXT NOT NULL,
    auth_mode TEXT NOT NULL,
    default_tool_rules_json TEXT NOT NULL,
    org_hard_ceiling_mode TEXT,
    tool_descriptors_json TEXT NOT NULL,
    tool_schema_revision INTEGER NOT NULL,
    catalog_revision INTEGER NOT NULL,
    state TEXT NOT NULL,
    registered_by_person_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX mcp_connector_catalog_by_scope
    ON mcp_connector_catalog (scope_kind, connector_id);

-- E4 Connected Account metadata (no secrets). ownership_kind: 'org_shared' |
-- 'personal_owner_only'; owner_person_id non-NULL iff 'personal_owner_only'.
-- provider_subject is NULL until the first activation reports it. access_state:
-- 'replacing' | 'connected' | 'disconnecting' | 'disconnected'; credential_state:
-- 'active' | 'degraded' | 'reauth_required'. account_generation bumps on
-- activation and on disconnect; Vault alone owns credential_version.
CREATE TABLE mcp_connected_accounts (
    account_id TEXT PRIMARY KEY NOT NULL,
    connector_id TEXT NOT NULL REFERENCES mcp_connector_catalog(connector_id),
    ownership_kind TEXT NOT NULL,
    owner_person_id TEXT,
    provider_subject TEXT,
    granted_scopes_json TEXT NOT NULL,
    pinned_hosts_json TEXT NOT NULL,
    access_state TEXT NOT NULL,
    credential_state TEXT NOT NULL,
    account_generation INTEGER NOT NULL,
    pending_ceremony_id TEXT,
    last_activated_ceremony_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE UNIQUE INDEX mcp_connected_accounts_natural_identity
    ON mcp_connected_accounts (connector_id, ownership_kind, COALESCE(owner_person_id, ''), provider_subject)
    WHERE provider_subject IS NOT NULL;
CREATE INDEX mcp_connected_accounts_by_owner
    ON mcp_connected_accounts (owner_person_id, connector_id);

-- E3 Workspace Attachment (C1 explicit opt-in). binding_kind: 'no_auth' |
-- 'org_shared' | 'personal_owner_only'; owner_person_id non-NULL iff
-- 'personal_owner_only'; account_id NULL for 'no_auth' and for a personal
-- attachment its owner has not bound yet. workspace_manager_ceiling and
-- owner_personal_default: 'allow' | 'ask' | 'deny' (the latter non-NULL iff
-- personal). subject_policy: 'all_members_and_machines' | 'explicit_allowlist'
-- | 'owner_only'. loading_mode: 'indirect' | 'direct'. state: 'enabled' |
-- 'paused' | 'detached'; a re-attach reuses the row and bumps
-- attachment_revision. workspace_policy_revision counts every rule, ceiling
-- and grant change on the attachment.
CREATE TABLE workspace_mcp_attachments (
    attachment_id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    connector_id TEXT NOT NULL REFERENCES mcp_connector_catalog(connector_id),
    account_id TEXT REFERENCES mcp_connected_accounts(account_id),
    binding_kind TEXT NOT NULL,
    owner_person_id TEXT,
    workspace_manager_ceiling TEXT NOT NULL,
    owner_personal_default TEXT,
    subject_policy TEXT NOT NULL,
    attachment_alias TEXT NOT NULL,
    loading_mode TEXT NOT NULL,
    state TEXT NOT NULL,
    attachment_revision INTEGER NOT NULL,
    workspace_policy_revision INTEGER NOT NULL,
    attached_by_person_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE UNIQUE INDEX workspace_mcp_attachments_alias
    ON workspace_mcp_attachments (workspace_id, attachment_alias);
CREATE UNIQUE INDEX workspace_mcp_attachments_binding
    ON workspace_mcp_attachments (workspace_id, connector_id, COALESCE(account_id, ''), COALESCE(owner_person_id, ''));
CREATE INDEX workspace_mcp_attachments_by_owner
    ON workspace_mcp_attachments (owner_person_id, workspace_id);

-- Per-subject narrowing grants (D15). subject_kind: 'machine' | 'workspace_bot'
-- | 'person'; ceiling_mode: 'inherit' | 'ask' | 'deny' (never looser than the
-- attachment); state: 'active' | 'revoked'. A Workspace Bot reaches an
-- attachment only through an active grant.
CREATE TABLE workspace_mcp_subject_grants (
    grant_id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    attachment_id TEXT NOT NULL REFERENCES workspace_mcp_attachments(attachment_id),
    subject_kind TEXT NOT NULL,
    subject_id TEXT NOT NULL,
    ceiling_mode TEXT NOT NULL,
    granted_by_person_id TEXT NOT NULL,
    state TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE UNIQUE INDEX workspace_mcp_subject_grants_subject
    ON workspace_mcp_subject_grants (attachment_id, subject_kind, subject_id);

-- E5 exact-tool rule. override_source: 'inherit' | 'explicit'; explicit_mode
-- NULL iff 'inherit', otherwise 'allow' | 'ask' | 'deny' ('auto_decide' is
-- reserved and refused in v1). reviewed_tool_schema_revision must equal the
-- tool's current descriptor schema_revision or the tool is denied.
CREATE TABLE workspace_tool_rules (
    rule_id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    attachment_id TEXT NOT NULL REFERENCES workspace_mcp_attachments(attachment_id),
    tool_name TEXT NOT NULL,
    override_source TEXT NOT NULL,
    explicit_mode TEXT,
    reviewed_tool_schema_revision INTEGER NOT NULL,
    updated_by_person_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE UNIQUE INDEX workspace_tool_rules_tool
    ON workspace_tool_rules (attachment_id, tool_name);

-- E8 preview -> confirm draft. state: 'proposed' | 'accepted' | 'rejected' |
-- 'superseded' | 'expired'; decided_by_person_id non-NULL iff 'accepted' or
-- 'rejected'; decided_at non-NULL iff terminal.
CREATE TABLE mcp_policy_proposals (
    proposal_id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    attachment_id TEXT NOT NULL REFERENCES workspace_mcp_attachments(attachment_id),
    created_by_person_id TEXT NOT NULL,
    expected_policy_revision INTEGER NOT NULL,
    expected_catalog_revision INTEGER NOT NULL,
    expected_attachment_revision INTEGER NOT NULL,
    proposed_diff_json TEXT NOT NULL,
    state TEXT NOT NULL,
    decided_by_person_id TEXT,
    decided_at TEXT,
    expires_at TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX mcp_policy_proposals_by_attachment
    ON mcp_policy_proposals (attachment_id, state, proposal_id);

-- Append-only attachment policy history. actor_kind: 'person' | 'system';
-- actor_person_id non-NULL iff 'person'. event_kind: 'attach' | 'detach' |
-- 'pause' | 'resume' | 'bind_account' | 'ceiling_updated' |
-- 'owner_default_updated' | 'rule_confirmed' | 'grant_updated' |
-- 'owner_left_autopaused'.
CREATE TABLE permission_change_events (
    event_id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    attachment_id TEXT NOT NULL REFERENCES workspace_mcp_attachments(attachment_id),
    actor_kind TEXT NOT NULL,
    actor_person_id TEXT,
    event_kind TEXT NOT NULL,
    prior_policy_revision INTEGER NOT NULL,
    new_policy_revision INTEGER NOT NULL,
    diff_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX permission_change_events_by_attachment
    ON permission_change_events (attachment_id, event_id);

-- E6 tool-call operation. op_key_source: 'envelope' (caller's UUIDv7
-- operation_key) | 'stock' (server-minted). state_kind: 'ready' | 'pending' |
-- 'armed' | 'completed' | 'ambiguous' | 'not_dispatched' | 'result_expired'.
-- ambiguous_reason non-NULL iff 'ambiguous'; not_dispatched_reason non-NULL iff
-- 'not_dispatched'. result_json is bounded to 256 KB in Rust.
CREATE TABLE mcp_operations (
    operation_id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    op_authority TEXT NOT NULL,
    op_principal TEXT NOT NULL,
    op_item TEXT NOT NULL,
    op_key_source TEXT NOT NULL,
    attachment_id TEXT NOT NULL REFERENCES workspace_mcp_attachments(attachment_id),
    account_id TEXT REFERENCES mcp_connected_accounts(account_id),
    account_generation INTEGER NOT NULL,
    tool_name TEXT NOT NULL,
    intent_digest TEXT NOT NULL,
    canonical_invocation_json TEXT,
    result_json TEXT,
    backend_kind TEXT NOT NULL,
    state_kind TEXT NOT NULL,
    revision INTEGER NOT NULL,
    approval_id TEXT REFERENCES durable_action_approvals(approval_id),
    dispatch_lease_id TEXT,
    armed_deadline_ms INTEGER,
    poll_token_hash TEXT,
    ambiguous_reason TEXT,
    not_dispatched_reason TEXT,
    expires_at TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE UNIQUE INDEX mcp_operations_key
    ON mcp_operations (op_authority, op_principal, op_item);
CREATE INDEX mcp_operations_stock_pending
    ON mcp_operations (workspace_id, op_principal, attachment_id, intent_digest, state_kind);

-- E7 MCP security pins on a durable_action_approvals row (kind
-- 'mcp_tool_call'). caller_kind: 'machine_session' | 'person_oauth' |
-- 'workspace_bot'; caller_person_id non-NULL iff 'person_oauth';
-- source_session_id, source_machine_id and source_router_run_id non-NULL iff
-- 'machine_session'; source_bot_id non-NULL iff 'workspace_bot'.
-- required_approver_person_id is non-NULL iff the account is personal (F-35).
CREATE TABLE mcp_tool_approval_details (
    approval_id TEXT PRIMARY KEY NOT NULL REFERENCES durable_action_approvals(approval_id),
    operation_id TEXT NOT NULL REFERENCES mcp_operations(operation_id),
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    caller_kind TEXT NOT NULL,
    caller_person_id TEXT,
    source_session_id TEXT,
    source_machine_id TEXT,
    source_router_run_id TEXT,
    source_bot_id TEXT,
    attachment_id TEXT NOT NULL REFERENCES workspace_mcp_attachments(attachment_id),
    account_id TEXT REFERENCES mcp_connected_accounts(account_id),
    account_generation INTEGER NOT NULL,
    tool_name TEXT NOT NULL,
    intent_digest TEXT NOT NULL,
    required_approver_person_id TEXT,
    admission_revisions_json TEXT NOT NULL,
    consume_deadline_ms INTEGER,
    consumed_at TEXT,
    armed_lease_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE UNIQUE INDEX mcp_tool_approval_details_operation
    ON mcp_tool_approval_details (operation_id);
CREATE INDEX mcp_tool_approval_details_by_approver
    ON mcp_tool_approval_details (workspace_id, required_approver_person_id, approval_id);

-- Plain bounded operational log of one operation's outcomes. actor_kind:
-- 'caller' | 'person' | 'system'. outcome: 'allowed' | 'pending' | 'approved' |
-- 'declined' | 'denied' | 'armed' | 'completed' | 'ambiguous' |
-- 'not_dispatched'.
CREATE TABLE mcp_operation_audit_log (
    event_id TEXT PRIMARY KEY NOT NULL,
    operation_id TEXT NOT NULL REFERENCES mcp_operations(operation_id),
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces(workspace_id),
    actor_kind TEXT NOT NULL,
    actor_id TEXT,
    capability_ref TEXT NOT NULL,
    outcome TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX mcp_operation_audit_log_by_operation
    ON mcp_operation_audit_log (operation_id, event_id);

-- The independent owner reference for the MCP due projection: a pending
-- approval at its expiry, an approved unconsumed one at its consume deadline,
-- and an armed operation at its armed deadline. Stored times are
-- YYYY-MM-DDTHH:MM:SS.mmmZ, so the whole seconds and milliseconds split exactly.
CREATE VIEW mcp_owner_due_times(work_kind, subject_key, occurrence_ms) AS
SELECT 'mcp_tool_approval', approval_id,
    unixepoch(substr(expires_at, 1, 19) || 'Z') * 1000 + CAST(substr(expires_at, 21, 3) AS INTEGER)
FROM durable_action_approvals
WHERE kind = 'mcp_tool_call' AND state = 'pending'
UNION ALL
SELECT 'mcp_tool_approval', d.approval_id, d.consume_deadline_ms
FROM mcp_tool_approval_details d
JOIN durable_action_approvals a ON a.approval_id = d.approval_id
WHERE a.kind = 'mcp_tool_call' AND a.state = 'approved' AND d.consumed_at IS NULL
    AND d.consume_deadline_ms IS NOT NULL
UNION ALL
SELECT 'mcp_operation', operation_id, armed_deadline_ms
FROM mcp_operations
WHERE state_kind = 'armed' AND armed_deadline_ms IS NOT NULL;
