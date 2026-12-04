SELECT r.approval_request_id,
       r.bot_id,
       r.bot_session_id,
       r.origin_kind,
       r.workspace_id,
       r.machine_id,
       r.summary,
       r.state,
       r.created_at,
       r.updated_at,
       a.actor_kind AS bot_actor_kind,
       b.workspace_id AS bot_workspace_id,
       s.bot_session_id AS joined_session_id,
       s.bot_id AS joined_session_bot_id,
       s.workspace_id AS joined_session_workspace_id
FROM switchboard_bot_approval_requests r
JOIN actor_switchboard_bots b ON b.bot_id = r.bot_id
JOIN actor_identities a ON a.actor_id = b.bot_id
LEFT JOIN switchboard_bot_internal_sessions s ON s.bot_session_id = r.bot_session_id
WHERE (?1 IS NULL OR r.bot_id = ?1)
  AND (?2 IS NULL OR r.workspace_id = ?2 OR b.workspace_id = ?2 OR s.workspace_id = ?2)
  AND (?3 IS NULL OR r.approval_request_id > ?3)
ORDER BY r.approval_request_id ASC
LIMIT ?4
