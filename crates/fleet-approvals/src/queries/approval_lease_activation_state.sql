SELECT activation_id,activation_state,armed_at_ms,ended_at_ms
FROM approval_grant_lease_activations
WHERE approval_grant_lease_id=? AND router_run_id=? AND organization_id=? AND machine_id=? AND enrollment_id=?
