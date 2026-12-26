CREATE INDEX session_headers_by_workspace
ON session_headers (workspace_id, updated_at DESC, session_log_id DESC);
