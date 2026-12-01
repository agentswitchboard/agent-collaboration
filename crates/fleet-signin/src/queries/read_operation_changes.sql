SELECT id, request_id, kind, origin, actor_person_id, permission_checked, target_id, created_at, workspace_id, allowance_state
FROM signin_change_records
WHERE request_id >= ?1 AND request_id < ?2
ORDER BY request_id
LIMIT 2
