INSERT INTO approval_grant_leases
(approval_grant_lease_id,organization_id,workspace_id,issuer_person_id,issuer_org_revision,
issuer_person_revision,issuer_membership_generation,issuer_workspace_auth_epoch,target_kind,target_session_id,duration_preset,
duration_ms,granted_at_ms,hard_expires_at_ms,state,created_at,updated_at)
VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,'pending_activation',?,?)
