SELECT side_session_id, request_id, lease_id, owner_person_id, parent_workspace_id,
       parent_session_id, state, keep_request_id, unfollowed_since_ms, expires_at_ms
FROM ephemeral_side_sessions
WHERE service_id = ? AND endpoint_id = ? AND child_session_id = ?
