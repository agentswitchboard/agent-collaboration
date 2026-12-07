SELECT r.approval_request_id,
       r.bot_id,
       r.bot_session_id,
       p.origin_kind,
       p.workspace_id,
       p.machine_id,
       r.summary,
       r.state,
       p.created_at,
       p.updated_at,
       a.actor_kind AS bot_actor_kind,
       b.workspace_id AS bot_workspace_id,
       s.bot_session_id AS joined_session_id,
       s.bot_id AS joined_session_bot_id,
       s.workspace_id AS joined_session_workspace_id
FROM workspace_bot_approval_requests r
LEFT JOIN approval_requests p ON p.approval_row_id = r.approval_request_id
LEFT JOIN actor_workspace_bots b ON b.bot_id = r.bot_id
LEFT JOIN actor_identities a ON a.actor_id = b.bot_id
LEFT JOIN workspace_bot_internal_sessions s ON s.bot_session_id = r.bot_session_id
WHERE (?1 IS NULL OR r.bot_id = ?1)
  AND (?2 IS NULL OR p.workspace_id = ?2 OR b.workspace_id = ?2 OR s.workspace_id = ?2)
  AND (?3 IS NULL OR r.approval_request_id > ?3)
  -- A person sees only approvals of bots in their workspaces, chosen before the limit.
  AND (?5 IS NULL OR b.workspace_id IN (SELECT value FROM json_each(?5)))
ORDER BY r.approval_request_id ASC
LIMIT ?4
