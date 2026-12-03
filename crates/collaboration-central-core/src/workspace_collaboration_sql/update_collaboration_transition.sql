UPDATE workspace_collaborations
SET state = ?1,
    accepted_by_workspace_id = ?2,
    accepted_by_person_id = ?3,
    accepted_at = ?4,
    revoked_by_workspace_id = ?5,
    revoked_by_person_id = ?6,
    revoked_at = ?7,
    updated_at = ?8
WHERE collaboration_id = ?9 AND state = ?10
