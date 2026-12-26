SELECT desired_state, closed_at_ms, closed_count, registration_phase, attachment_generation
FROM provider_session_records
WHERE target_session_id = ?
LIMIT 2
