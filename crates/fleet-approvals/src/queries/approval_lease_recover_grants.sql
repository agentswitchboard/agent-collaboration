SELECT l.*, (SELECT count(*) FROM approval_grant_lease_activations live
    WHERE live.approval_grant_lease_id=l.approval_grant_lease_id AND live.activation_state='armed') AS armed_run_count, m.role AS current_role, m.state AS membership_state, m.membership_generation, m.added_via,
       m.removed_at, m.removed_by_person_id, o.minimum_revision AS org_revision, o.state AS org_state,
       p.minimum_revision AS person_revision, p.state AS person_state
FROM approval_grant_leases l
LEFT JOIN workspace_members m ON m.workspace_id=l.workspace_id AND m.person_id=l.issuer_person_id
LEFT JOIN signin_authorization_floors o ON o.id=l.organization_id
LEFT JOIN signin_person_authorization_floors p ON p.organization_id=l.organization_id AND p.person_id=l.issuer_person_id
WHERE l.organization_id=? AND l.state IN ('pending_activation','active') AND hard_expires_at_ms>?
