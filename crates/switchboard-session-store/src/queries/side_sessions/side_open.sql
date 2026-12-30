INSERT INTO ephemeral_side_sessions
(side_session_id, request_id, lease_id, owner_person_id, parent_workspace_id,
 service_id, endpoint_id, parent_session_id, child_session_id, state,
 unfollowed_since_ms, expires_at_ms, created_at, updated_at)
VALUES (?,?,?,?,?,?,?,?,?,'active',?,?,?,?)
