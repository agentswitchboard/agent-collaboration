UPDATE provider_session_records
SET requested_model = COALESCE(?1, requested_model),
    requested_effort = CASE
        WHEN ?1 IS NOT NULL AND requested_model IS NOT ?1 THEN ?2
        ELSE COALESCE(?2, requested_effort)
    END,
    updated_at_ms = MAX(updated_at_ms, ?3)
WHERE target_service_id = ?4 AND target_endpoint_id = ?5 AND target_session_id = ?6
  AND (registration_phase IS NULL OR registration_phase = 'registered')
