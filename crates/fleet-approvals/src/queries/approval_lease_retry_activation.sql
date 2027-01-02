SELECT l.hard_expires_at_ms
FROM approval_grant_lease_activations a INDEXED BY approval_grant_lease_activations_run_pair
CROSS JOIN approval_grant_leases l ON l.approval_grant_lease_id=a.approval_grant_lease_id
CROSS JOIN approval_router_runs r ON r.router_run_id=a.router_run_id
CROSS JOIN login_machine_allowances m ON m.machine_id=a.machine_id AND m.workspace_id=l.workspace_id AND m.state='active'
WHERE a.approval_grant_lease_id=?1 AND a.router_run_id=?2 AND a.organization_id=?3
  AND a.machine_id=?4 AND a.enrollment_id=?5 AND a.activation_state='pending_arm'
  AND a.armed_at_ms IS NULL AND a.ended_at_ms IS NULL AND r.retired_at IS NULL
  AND r.machine_id=a.machine_id AND r.enrollment_id=a.enrollment_id AND r.organization_id=a.organization_id
  AND l.organization_id=a.organization_id AND l.state IN ('pending_activation','active')
  AND l.hard_expires_at_ms>?6 AND l.granted_at_ms<=?6
