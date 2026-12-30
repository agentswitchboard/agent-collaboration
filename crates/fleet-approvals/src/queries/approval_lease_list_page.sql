WITH visible_ids AS (
    SELECT entry.value AS lease_id
    FROM json_each(?2) AS workspace
    CROSS JOIN json_each(CASE WHEN ?5 THEN '["pending_activation","active","expired","revoked","target_ended"]'
                              ELSE '["pending_activation","active"]' END) AS phase
    CROSS JOIN json_each((
        SELECT json_group_array(approval_grant_lease_id) FROM (
            SELECT approval_grant_lease_id FROM approval_grant_leases INDEXED BY approval_grant_leases_by_workspace
            WHERE organization_id=?1 AND workspace_id=workspace.value AND state=phase.value
              AND approval_grant_lease_id>?4
              AND (erase_after_ms IS NULL OR erase_after_ms>?6)
            ORDER BY approval_grant_lease_id LIMIT ?7
        )
    )) AS entry
    WHERE ?3 IS NULL OR workspace.value=?3
    ORDER BY entry.value LIMIT ?7
)
SELECT l.*, (SELECT count(*) FROM approval_grant_lease_activations a
    WHERE a.approval_grant_lease_id=l.approval_grant_lease_id AND a.activation_state='armed') AS armed_run_count, m.role AS current_role, m.state AS membership_state, m.membership_generation, m.workspace_auth_epoch, m.added_via,
       m.removed_at, m.removed_by_person_id, o.minimum_revision AS org_revision, o.state AS org_state,
       p.minimum_revision AS person_revision, p.state AS person_state
FROM visible_ids v CROSS JOIN approval_grant_leases l ON l.approval_grant_lease_id=v.lease_id
LEFT JOIN workspace_members m ON m.workspace_id=l.workspace_id AND m.person_id=l.issuer_person_id
LEFT JOIN signin_authorization_floors o ON o.id=l.organization_id
LEFT JOIN signin_person_authorization_floors p ON p.organization_id=l.organization_id AND p.person_id=l.issuer_person_id
ORDER BY v.lease_id LIMIT ?7
