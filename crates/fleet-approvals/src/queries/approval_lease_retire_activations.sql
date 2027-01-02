UPDATE approval_grant_lease_activations
SET activation_state='retired', ended_at_ms=?,updated_at=?
WHERE organization_id=? AND router_run_id=? AND activation_state IN ('pending_arm','armed')
