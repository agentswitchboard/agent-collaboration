UPDATE approval_grant_lease_activations
SET activation_state=?,ended_at_ms=?,updated_at=?
WHERE approval_grant_lease_id=? AND activation_state IN ('pending_arm','armed')
