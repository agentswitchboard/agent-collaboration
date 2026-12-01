SELECT machine.machine_id, machine.label, machine.state, machine.enrollment_generation,
       machine.created_at, machine.updated_at,
       COALESCE(
           (SELECT current.approval_id FROM login_machine_approvals AS current
            WHERE current.machine_id = machine.machine_id AND current.state = 'enrolled'),
           (SELECT ended.approval_id FROM login_machine_approvals AS ended
            WHERE ended.machine_id = machine.machine_id AND ended.machine_client_id IS NOT NULL
            ORDER BY ended.approval_id DESC LIMIT 1)
       ) AS enrollment_id
FROM login_machines AS machine
WHERE machine.enrollment_generation > 0
  AND (?1 = 'all' OR machine.state = ?1)
  AND machine.machine_id > ?2
ORDER BY machine.machine_id
LIMIT ?3
