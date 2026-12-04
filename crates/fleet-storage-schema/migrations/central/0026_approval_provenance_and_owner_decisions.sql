-- The holder lifecycle also owns session-free parked calls and stop tombstones.
-- Keep its row IDs, request fences, destinations, retention and due view intact.
ALTER TABLE approval_requests RENAME TO approval_lifecycle_requests;

-- Runtime provenance has one row per machine Session or Switchboard bot approval.
CREATE TABLE approval_requests (
    approval_row_id TEXT NOT NULL PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces (workspace_id),
    origin_kind TEXT NOT NULL,
    machine_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX approval_requests_by_workspace
ON approval_requests (workspace_id, origin_kind, approval_row_id);

-- A provider request can only inherit the exact original holder Session's
-- workspace. A missing or mismatched binding fails the migration at NOT NULL.
INSERT INTO approval_requests (
    approval_row_id, workspace_id, origin_kind, machine_id, created_at, updated_at
)
SELECT request.approval_row_id, workspace.workspace_id, 'machine_session', request.machine_id,
       request.created_at, request.updated_at
FROM approval_lifecycle_requests AS request
LEFT JOIN actor_machine_sessions AS holder
    ON holder.central_session_id = request.holder_session_id
    AND holder.machine_id = request.machine_id
    AND holder.enrollment_id = request.enrollment_id
    AND request.request_kind IN ('provider_approval', 'provider_question')
    AND request.record_state IN ('waiting', 'ended')
LEFT JOIN directory_workspaces AS workspace ON workspace.workspace_id = holder.workspace_id
WHERE request.record_state <> 'stopped_before_raise'
  AND (request.request_kind IS NULL OR request.request_kind <> 'unproven_call');

-- Bring the existing bot rows under the same owner while retaining their bot
-- details. The join also rejects mismatches in already stored bot provenance.
INSERT INTO approval_requests (
    approval_row_id, workspace_id, origin_kind, machine_id, created_at, updated_at
)
SELECT request.approval_request_id, workspace.workspace_id, request.origin_kind,
       request.machine_id, request.created_at, request.updated_at
FROM switchboard_bot_approval_requests AS request
LEFT JOIN actor_switchboard_bots AS bot ON bot.bot_id = request.bot_id
LEFT JOIN actor_identities AS actor ON actor.actor_id = bot.bot_id
LEFT JOIN switchboard_bot_internal_sessions AS session ON session.bot_session_id = request.bot_session_id
LEFT JOIN directory_workspaces AS workspace
    ON workspace.workspace_id = request.workspace_id
    AND workspace.workspace_id = bot.workspace_id
    AND actor.actor_kind = 'switchboard_bot'
    AND request.origin_kind = 'switchboard_bot'
    AND request.machine_id IS NULL
    AND (request.bot_session_id IS NULL OR (session.bot_id = bot.bot_id AND session.workspace_id = workspace.workspace_id));

ALTER TABLE switchboard_bot_approval_requests RENAME TO switchboard_bot_approval_details_before_provenance;

CREATE TABLE switchboard_bot_approval_requests (
    approval_request_id TEXT NOT NULL PRIMARY KEY REFERENCES approval_requests (approval_row_id),
    bot_id TEXT NOT NULL REFERENCES actor_switchboard_bots (bot_id),
    bot_session_id TEXT REFERENCES switchboard_bot_internal_sessions (bot_session_id),
    summary TEXT NOT NULL,
    state TEXT NOT NULL
);

INSERT INTO switchboard_bot_approval_requests (
    approval_request_id, bot_id, bot_session_id, summary, state
)
SELECT approval_request_id, bot_id, bot_session_id, summary, state
FROM switchboard_bot_approval_details_before_provenance;

DROP TABLE switchboard_bot_approval_details_before_provenance;

CREATE INDEX switchboard_bot_approval_requests_by_bot
ON switchboard_bot_approval_requests (bot_id, approval_request_id);

-- The immutable proposal reserves the Workspace entry ID. The existence of
-- that exact entry in its owning Workspace is the final approval outcome.
CREATE TABLE approval_owner_decision_proposals (
    entry_id TEXT NOT NULL PRIMARY KEY,
    request_id TEXT NOT NULL UNIQUE,
    proposer_session_id TEXT NOT NULL REFERENCES actor_machine_sessions (central_session_id),
    workspace_id TEXT NOT NULL REFERENCES directory_workspaces (workspace_id),
    draft_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
