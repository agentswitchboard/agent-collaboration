SELECT l.*, (SELECT count(*) FROM approval_grant_lease_activations live
    WHERE live.approval_grant_lease_id=l.approval_grant_lease_id AND live.activation_state='armed') AS armed_run_count, a.activation_id, a.armed_at_ms
FROM approval_grant_leases l
JOIN approval_grant_lease_activations a ON a.approval_grant_lease_id=l.approval_grant_lease_id
JOIN login_machine_allowances m ON m.machine_id=a.machine_id AND m.workspace_id=l.workspace_id AND m.state='active'
JOIN approval_router_runs r ON r.router_run_id=a.router_run_id AND r.retired_at IS NULL
WHERE l.organization_id=? AND l.workspace_id=? AND l.state='active'
AND (l.target_kind='workspace_root' OR (l.target_kind='top_session' AND l.target_session_id=?))
AND a.organization_id=l.organization_id AND a.router_run_id=? AND a.machine_id=? AND a.enrollment_id=?
AND a.activation_state='armed' AND a.armed_at_ms<=? AND a.ended_at_ms IS NULL
ORDER BY l.target_kind
LIMIT 2
