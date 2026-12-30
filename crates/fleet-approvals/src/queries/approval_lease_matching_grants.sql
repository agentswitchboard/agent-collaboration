WITH candidates AS MATERIALIZED (
    SELECT approval_grant_lease_id FROM approval_grant_leases INDEXED BY approval_grant_leases_one_live_top_session
    WHERE organization_id=?1 AND workspace_id=?2 AND target_kind='top_session'
      AND target_session_id=?3 AND state IN ('pending_activation','active')
    UNION ALL
    SELECT approval_grant_lease_id FROM approval_grant_leases INDEXED BY approval_grant_leases_one_live_workspace_root
    WHERE organization_id=?1 AND workspace_id=?2 AND target_kind='workspace_root'
      AND state IN ('pending_activation','active')
)
SELECT l.*, CAST((SELECT count(*) FROM approval_grant_lease_activations live
    WHERE live.approval_grant_lease_id=l.approval_grant_lease_id AND live.activation_state='armed') AS INTEGER) AS "armed_run_count!: i64", a.activation_id, a.armed_at_ms
FROM candidates c
CROSS JOIN approval_grant_leases l ON l.approval_grant_lease_id=c.approval_grant_lease_id
CROSS JOIN approval_grant_lease_activations a INDEXED BY approval_grant_lease_activations_run_pair
    ON a.approval_grant_lease_id=c.approval_grant_lease_id AND a.router_run_id=?4
CROSS JOIN login_machine_allowances m ON m.machine_id=?5 AND m.workspace_id=?2 AND m.state='active'
CROSS JOIN approval_router_runs r ON r.router_run_id=?4 AND r.retired_at IS NULL
WHERE l.state='active' AND a.organization_id=?1 AND a.machine_id=?5 AND a.enrollment_id=?6
  AND a.activation_state='armed' AND a.armed_at_ms<=?7 AND a.ended_at_ms IS NULL
ORDER BY l.target_kind LIMIT 2
