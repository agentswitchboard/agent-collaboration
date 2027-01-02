SELECT organization_id,machine_id,enrollment_id,router_run_id
FROM approval_grant_lease_activations
WHERE approval_grant_lease_id=? AND activation_state IN ('pending_arm','armed')
