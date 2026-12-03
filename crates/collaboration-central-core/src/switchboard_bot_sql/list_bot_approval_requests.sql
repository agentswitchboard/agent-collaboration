SELECT approval_request_id,
       bot_id,
       bot_session_id,
       origin_kind,
       workspace_id,
       machine_id,
       summary,
       state,
       created_at,
       updated_at
FROM switchboard_bot_approval_requests
WHERE (?1 IS NULL OR bot_id = ?1)
  AND (?2 IS NULL OR workspace_id = ?2)
  AND (?3 IS NULL OR approval_request_id > ?3)
ORDER BY approval_request_id ASC
LIMIT ?4
