SELECT COUNT(*) AS active_allowances
FROM login_machine_allowances
WHERE machine_id = ?1 AND state = 'active'
