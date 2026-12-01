SELECT workspace.state AS workspace_state, allowance.state AS allowance_state
FROM (SELECT 1) AS requested
LEFT JOIN directory_workspaces AS workspace ON workspace.workspace_id = ?1
LEFT JOIN login_machine_allowances AS allowance
    ON allowance.workspace_id = ?1 AND allowance.machine_id = ?2
