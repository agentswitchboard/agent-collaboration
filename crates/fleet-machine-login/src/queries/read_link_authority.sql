SELECT 'machine' AS row_kind, machine_id, state, enrollment_generation, NULL AS approval_id, NULL AS base_generation, NULL AS end_reason, NULL AS machine_client_id, NULL AS last_grant_at, NULL AS ended_at FROM login_machines WHERE machine_id = ?
UNION ALL
SELECT 'candidate' AS row_kind, m.machine_id, a.state, NULL AS enrollment_generation, a.approval_id, a.base_generation, a.end_reason, a.machine_client_id, a.last_grant_at, a.ended_at FROM login_machine_approvals a LEFT JOIN login_machines m ON m.machine_id = a.machine_id WHERE a.approval_id = ?
UNION ALL
SELECT 'active' AS row_kind, m.machine_id, a.state, NULL AS enrollment_generation, a.approval_id, a.base_generation, a.end_reason, a.machine_client_id, a.last_grant_at, a.ended_at FROM login_machine_approvals a INNER JOIN login_machines m ON m.machine_id = a.machine_id WHERE a.machine_id = ? AND a.state = 'enrolled'
