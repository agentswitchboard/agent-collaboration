SELECT workspace_id, role, state, membership_generation, added_via, removed_at, removed_by_person_id
FROM workspace_members INDEXED BY workspace_members_by_person
WHERE person_id = ?1
ORDER BY workspace_id
