SELECT state, role, membership_generation, added_via, removed_at, removed_by_person_id
FROM workspace_members
WHERE workspace_id = ?1 AND person_id = ?2
