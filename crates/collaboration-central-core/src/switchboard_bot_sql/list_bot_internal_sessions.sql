SELECT s.bot_session_id,
       s.bot_id,
       s.workspace_id,
       s.session_state,
       s.started_at,
       s.ended_at,
       s.created_at,
       s.updated_at,
       a.actor_kind AS bot_actor_kind,
       b.workspace_id AS bot_workspace_id
FROM switchboard_bot_internal_sessions s
JOIN actor_switchboard_bots b ON b.bot_id = s.bot_id
JOIN actor_identities a ON a.actor_id = b.bot_id
WHERE s.bot_id = ?1
  AND (?2 IS NULL OR s.bot_session_id > ?2)
ORDER BY s.bot_session_id ASC
LIMIT ?3
