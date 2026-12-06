SELECT state, role, membership_generation
FROM workspace_members
WHERE workspace_id = ?1 AND person_id = ?2
