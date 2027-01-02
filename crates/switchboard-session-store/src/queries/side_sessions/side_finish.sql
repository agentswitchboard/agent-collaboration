UPDATE ephemeral_side_sessions SET state = ?, updated_at = ?, unfollowed_since_ms = NULL, expires_at_ms = NULL
WHERE side_session_id = ? AND owner_person_id = ? AND lease_id = ? AND state = 'active'
