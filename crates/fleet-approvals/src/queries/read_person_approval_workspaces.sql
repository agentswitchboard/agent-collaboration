SELECT workspace_id, role, state
FROM workspace_members INDEXED BY workspace_members_by_person
WHERE person_id = ?1
ORDER BY workspace_id
