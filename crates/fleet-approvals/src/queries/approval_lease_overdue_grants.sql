SELECT l.*, (SELECT count(*) FROM approval_grant_lease_activations live
    WHERE live.approval_grant_lease_id=l.approval_grant_lease_id AND live.activation_state='armed') AS armed_run_count
FROM approval_grant_leases l
WHERE organization_id=? AND state IN ('pending_activation','active') AND hard_expires_at_ms<=?
