INSERT INTO approval_grant_lease_activations (activation_id,approval_grant_lease_id,organization_id,
machine_id,enrollment_id,router_run_id,activation_state,created_at,updated_at)
SELECT ?1,?2,?3,?4,?5,?6,'pending_arm',?7,?7
FROM approval_router_runs r
JOIN login_machine_allowances m ON m.machine_id=r.machine_id AND m.workspace_id=?8 AND m.state='active'
WHERE r.router_run_id=?6 AND r.organization_id=?3 AND r.machine_id=?4 AND r.enrollment_id=?5 AND r.retired_at IS NULL
AND (?9 IS NULL OR EXISTS(SELECT 1
FROM actor_machine_sessions
WHERE central_session_id=?9
AND current_machine_id=?4 AND current_enrollment_id=?5 AND workspace_id=?8 AND session_state='active' AND session_kind='ordinary'))
ON CONFLICT(approval_grant_lease_id,router_run_id) DO NOTHING
