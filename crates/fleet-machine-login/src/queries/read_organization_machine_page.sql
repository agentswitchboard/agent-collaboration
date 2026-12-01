SELECT machine.machine_id, machine.label, machine.state, machine.enrollment_generation,
       machine.created_at, machine.updated_at,
       CASE machine.state
           -- An enrolled machine names only the live enrollment whose activation
           -- set its generation. None is corrupt and decodes as such; it never
           -- falls back to an ended enrollment.
           WHEN 'enrolled' THEN (
               SELECT current.approval_id FROM login_machine_approvals AS current
               WHERE current.machine_id = machine.machine_id AND current.state = 'enrolled'
                 AND current.base_generation + 1 = machine.enrollment_generation)
           -- Any other machine names the enrollment that completed last, by the
           -- durable generation it activated, never by its id's order. A
           -- completion needs the machine at its base generation and advances
           -- it, so no two completed enrollments share one.
           ELSE (
               SELECT ended.approval_id FROM login_machine_approvals AS ended
               WHERE ended.machine_id = machine.machine_id AND ended.machine_client_id IS NOT NULL
               ORDER BY ended.base_generation DESC LIMIT 1)
       END AS enrollment_id
FROM login_machines AS machine
WHERE machine.enrollment_generation > 0
  AND (?1 = 'all' OR machine.state = ?1)
  AND machine.machine_id > ?2
ORDER BY machine.machine_id
LIMIT ?3
