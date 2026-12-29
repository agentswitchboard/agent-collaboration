SELECT l.*, (SELECT count(*) FROM approval_grant_lease_activations live
    WHERE live.approval_grant_lease_id=l.approval_grant_lease_id AND live.activation_state='armed') AS armed_run_count
FROM approval_grant_lease_activations a
JOIN approval_grant_leases l ON l.approval_grant_lease_id=a.approval_grant_lease_id
WHERE a.organization_id=? AND a.router_run_id=? AND a.activation_state IN ('pending_arm','armed')
