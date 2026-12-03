INSERT INTO workspace_collaborations (
    collaboration_id, workspace_a_id, workspace_b_id, state,
    proposed_by_workspace_id, proposed_by_person_id,
    accepted_by_workspace_id, accepted_by_person_id, accepted_at,
    revoked_by_workspace_id, revoked_by_person_id, revoked_at,
    created_at, updated_at
) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
