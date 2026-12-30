WITH candidates AS (
    SELECT g.approval_grant_lease_id
    FROM login_machine_allowances a INDEXED BY login_machine_allowances_active
    CROSS JOIN approval_grant_leases g INDEXED BY approval_grant_leases_one_live_workspace_root
      ON g.organization_id=?1 AND g.workspace_id=a.workspace_id
    WHERE a.machine_id=?3 AND a.state='active' AND g.target_kind='workspace_root'
      AND g.state IN ('pending_activation','active') AND g.hard_expires_at_ms>?2
    UNION ALL
    SELECT g.approval_grant_lease_id
    FROM login_machine_allowances a INDEXED BY login_machine_allowances_active
    CROSS JOIN actor_machine_sessions s INDEXED BY actor_machine_sessions_by_workspace_machine_registered
      ON s.workspace_id=a.workspace_id AND s.current_machine_id=?3 AND s.current_enrollment_id=?4
    CROSS JOIN approval_grant_leases g INDEXED BY approval_grant_leases_one_live_top_session
      ON g.organization_id=?1 AND g.workspace_id=a.workspace_id AND g.target_session_id=s.central_session_id
    WHERE a.machine_id=?3 AND a.state='active' AND s.session_state='active' AND s.session_kind='ordinary'
      AND g.target_kind='top_session' AND g.state IN ('pending_activation','active') AND g.hard_expires_at_ms>?2
)
SELECT l.*, (SELECT count(*) FROM approval_grant_lease_activations live
    WHERE live.approval_grant_lease_id=l.approval_grant_lease_id AND live.activation_state='armed') AS armed_run_count, m.role AS current_role, m.state AS membership_state, m.membership_generation, m.workspace_auth_epoch, m.added_via,
       m.removed_at, m.removed_by_person_id, o.minimum_revision AS org_revision, o.state AS org_state,
       p.minimum_revision AS person_revision, p.state AS person_state
FROM candidates c CROSS JOIN approval_grant_leases l ON l.approval_grant_lease_id=c.approval_grant_lease_id
LEFT JOIN workspace_members m ON m.workspace_id=l.workspace_id AND m.person_id=l.issuer_person_id
LEFT JOIN signin_authorization_floors o ON o.id=l.organization_id
LEFT JOIN signin_person_authorization_floors p ON p.organization_id=l.organization_id AND p.person_id=l.issuer_person_id
