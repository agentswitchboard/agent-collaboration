SELECT target_service_id, target_endpoint_id, target_session_id, registration_phase,
       registration_attachment_json, registration_launch_json, central_session_id,
       central_settlement_json, attachment_generation
FROM provider_session_records AS saved
WHERE registration_phase = 'ended' AND attachment_generation IS NOT NULL
  AND NOT EXISTS (
      SELECT 1 FROM provider_session_records AS other
      WHERE other.target_session_id = saved.target_session_id AND other.rowid != saved.rowid
  )
