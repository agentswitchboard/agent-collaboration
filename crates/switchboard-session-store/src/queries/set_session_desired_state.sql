UPDATE provider_session_records
SET desired_state = ?, closed_at_ms = ?, updated_at_ms = MAX(updated_at_ms, ?),
    closed_count = closed_count + ?
WHERE target_service_id = ? AND target_endpoint_id = ? AND target_session_id = ?
  AND (registration_phase IS NULL OR registration_phase = 'registered')
  AND desired_state != 'archived'
