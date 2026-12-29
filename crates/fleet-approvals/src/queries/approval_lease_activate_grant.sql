UPDATE approval_grant_leases
SET state='active',updated_at=?
WHERE approval_grant_lease_id=? AND state IN ('pending_activation','active') AND hard_expires_at_ms>?
