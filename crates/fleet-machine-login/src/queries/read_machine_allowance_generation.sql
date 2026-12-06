SELECT state, allowance_generation
FROM login_machine_allowances
WHERE machine_id = ?1 AND workspace_id = ?2
