UPDATE ephemeral_side_sessions SET unfollowed_since_ms = ?, expires_at_ms = ?, updated_at = ?
WHERE side_session_id = ? AND owner_person_id = ? AND lease_id = ? AND state = 'active'
AND ((expires_at_ms IS NULL AND unfollowed_since_ms IS NULL AND ? IS NOT NULL)
     OR (expires_at_ms > ? AND unfollowed_since_ms IS NOT NULL AND ? IS NULL))
