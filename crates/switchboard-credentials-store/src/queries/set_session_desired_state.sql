UPDATE session_credentials
SET desired_state = ?, closed_at_ms = ?, updated_at = MAX(updated_at, ?)
WHERE central_session_id = ? AND attachment_generation = ? AND desired_state != 'archived'
