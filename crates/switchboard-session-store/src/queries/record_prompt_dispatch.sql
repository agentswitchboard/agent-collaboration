UPDATE provider_session_records
SET empty_unprompted = 0
WHERE target_service_id = ? AND target_endpoint_id = ? AND target_session_id = ?
  AND empty_unprompted = 1
