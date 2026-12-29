UPDATE approval_grant_leases
SET state=?,ended_at_ms=?,ended_reason=?,erase_after_ms=?,updated_at=?
WHERE approval_grant_lease_id=? AND state IN ('pending_activation','active')
