SELECT allowance.machine_id, allowance.workspace_id, allowance.updated_at,
       workspace.name AS workspace_name
FROM login_machine_allowances AS allowance
LEFT JOIN directory_workspaces AS workspace
    ON workspace.workspace_id = allowance.workspace_id
WHERE allowance.state = 'active'
  AND allowance.machine_id IN (SELECT value FROM json_each(?1))
  AND allowance.workspace_id IN (SELECT value FROM json_each(?2))
ORDER BY allowance.machine_id, allowance.workspace_id
