INSERT INTO approval_requests (
    approval_row_id,
    workspace_id,
    origin_kind,
    machine_id,
    created_at,
    updated_at
) VALUES (?1, ?2, 'machine_session', ?3, ?4, ?4)
