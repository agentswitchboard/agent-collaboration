UPDATE ephemeral_side_sessions SET unfollowed_since_ms = ?, expires_at_ms = ?, updated_at = ?
WHERE state = 'active' AND unfollowed_since_ms IS NULL AND expires_at_ms IS NULL
  AND lease_id NOT IN (SELECT value FROM json_each(?) AS item)
