SELECT l.*, (SELECT count(*)
FROM approval_grant_lease_activations a
WHERE a.approval_grant_lease_id=l.approval_grant_lease_id AND a.activation_state='armed') AS armed_run_count
FROM approval_grant_leases l
WHERE approval_grant_lease_id=? AND organization_id=?
