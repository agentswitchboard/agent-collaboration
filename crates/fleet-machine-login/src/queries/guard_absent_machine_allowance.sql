UPDATE login_machines
SET updated_at = updated_at
WHERE machine_id = ?1
  AND NOT EXISTS (
      SELECT 1 FROM login_machine_allowances
      WHERE machine_id = ?1 AND workspace_id = ?2
  )
