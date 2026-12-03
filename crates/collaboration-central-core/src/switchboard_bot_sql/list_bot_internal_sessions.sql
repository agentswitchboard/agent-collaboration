SELECT bot_session_id,
       bot_id,
       workspace_id,
       session_state,
       started_at,
       ended_at,
       created_at,
       updated_at
FROM switchboard_bot_internal_sessions
WHERE bot_id = ?1
  AND (?2 IS NULL OR bot_session_id > ?2)
ORDER BY bot_session_id ASC
LIMIT ?3
