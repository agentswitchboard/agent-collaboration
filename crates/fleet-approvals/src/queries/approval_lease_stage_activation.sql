INSERT INTO approval_grant_lease_activations (activation_id,approval_grant_lease_id,organization_id,
machine_id,enrollment_id,router_run_id,activation_state,created_at,updated_at)
SELECT batch.value->>0, l.approval_grant_lease_id, ?2, r.machine_id, r.enrollment_id, r.router_run_id,
       'pending_arm', ?3, ?3
FROM json_each(?1) batch
CROSS JOIN approval_grant_leases l ON l.approval_grant_lease_id=batch.value->>1 AND l.organization_id=?2
CROSS JOIN approval_router_runs r ON r.router_run_id=batch.value->>2 AND r.organization_id=?2
CROSS JOIN login_machine_allowances m ON m.machine_id=r.machine_id AND m.workspace_id=l.workspace_id AND m.state='active'
WHERE r.machine_id=batch.value->>3 AND r.enrollment_id=batch.value->>4 AND r.retired_at IS NULL
AND l.state IN ('pending_activation','active')
AND (l.target_kind='workspace_root' OR EXISTS(SELECT 1 FROM actor_machine_sessions
    WHERE central_session_id=l.target_session_id AND current_machine_id=r.machine_id
      AND current_enrollment_id=r.enrollment_id AND workspace_id=l.workspace_id
      AND session_state='active' AND session_kind='ordinary'))
ON CONFLICT(approval_grant_lease_id,router_run_id) DO NOTHING
