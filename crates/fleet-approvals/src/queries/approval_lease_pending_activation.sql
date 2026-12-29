SELECT activation_id
FROM approval_grant_lease_activations
WHERE approval_grant_lease_id=? AND router_run_id=? AND activation_state='pending_arm'
