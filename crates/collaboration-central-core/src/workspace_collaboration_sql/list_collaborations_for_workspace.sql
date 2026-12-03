SELECT collaboration_id, workspace_a_id, workspace_b_id, state,
       proposed_by_workspace_id, proposed_by_person_id,
       accepted_by_workspace_id, accepted_by_person_id, accepted_at,
       revoked_by_workspace_id, revoked_by_person_id, revoked_at,
       created_at, updated_at
FROM workspace_collaborations
WHERE (workspace_a_id = ?1 OR workspace_b_id = ?1)
  AND (?2 IS NULL OR state = ?2)
  AND (?3 IS NULL OR collaboration_id > ?3)
ORDER BY collaboration_id ASC
LIMIT ?4
