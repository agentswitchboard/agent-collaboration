UPDATE login_machines
SET updated_at = updated_at
WHERE machine_id = ?1
  AND (
      SELECT COUNT(*) FROM login_machine_allowances
      WHERE machine_id = ?1 AND state = 'active'
  ) < ?2
