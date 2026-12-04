INSERT INTO switchboard_bot_approval_requests (
    approval_request_id,
    bot_id,
    bot_session_id,
    origin_kind,
    workspace_id,
    machine_id,
    summary,
    state,
    created_at,
    updated_at
) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
