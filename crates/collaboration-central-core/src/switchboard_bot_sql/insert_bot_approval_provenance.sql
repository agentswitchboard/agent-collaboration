INSERT INTO approval_requests (
    approval_row_id,
    workspace_id,
    origin_kind,
    machine_id,
    created_at,
    updated_at
) VALUES (?1, ?2, ?3, NULL, ?4, ?5)
