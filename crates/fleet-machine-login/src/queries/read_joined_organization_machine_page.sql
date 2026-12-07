SELECT machine.machine_id, machine.label, machine.state, machine.enrollment_generation,
       machine.created_at, machine.updated_at,
       CASE machine.state
           -- The same enrollment naming as read_organization_machine_page.sql.
           WHEN 'enrolled' THEN (
               SELECT current.approval_id FROM login_machine_approvals AS current
               WHERE current.machine_id = machine.machine_id AND current.state = 'enrolled'
                 AND current.base_generation + 1 = machine.enrollment_generation)
           ELSE (
               SELECT ended.approval_id FROM login_machine_approvals AS ended
               WHERE ended.machine_id = machine.machine_id AND ended.machine_client_id IS NOT NULL
               ORDER BY ended.base_generation DESC LIMIT 1)
       END AS enrollment_id
FROM login_machines AS machine
WHERE machine.enrollment_generation > 0
  AND (?1 = 'all' OR machine.state = ?1)
  AND machine.machine_id > ?2
  -- Only machines allowed into one of the given workspaces, decided before the
  -- page's limit so hidden machines never shape a page or its cursor.
  AND EXISTS (
      SELECT 1 FROM login_machine_allowances AS allowance
      WHERE allowance.machine_id = machine.machine_id
        AND allowance.state = 'active'
        AND allowance.workspace_id IN (SELECT value FROM json_each(?4)))
ORDER BY machine.machine_id
LIMIT ?3
