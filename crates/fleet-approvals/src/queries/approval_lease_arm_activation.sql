UPDATE approval_grant_lease_activations
SET activation_state='armed',armed_at_ms=?,updated_at=?
WHERE approval_grant_lease_id=? AND router_run_id=? AND activation_state='pending_arm'
