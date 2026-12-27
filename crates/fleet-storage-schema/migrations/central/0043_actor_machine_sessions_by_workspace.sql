CREATE INDEX actor_machine_sessions_by_workspace_registered
    ON actor_machine_sessions (workspace_id, registered_at DESC, central_session_id DESC);
CREATE INDEX actor_machine_sessions_by_workspace_machine_registered
    ON actor_machine_sessions (workspace_id, current_machine_id, registered_at DESC, central_session_id DESC);
