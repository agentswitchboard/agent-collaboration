SELECT target_service_id, target_endpoint_id, target_session_id, registration_attachment_json,
       central_session_id, closed_at_ms
FROM provider_session_records
WHERE registration_phase = 'registered' AND desired_state = 'closed'
  AND CASE WHEN json_valid(registration_attachment_json)
      THEN json_extract(registration_attachment_json, '$.enrollment_id') END = ?
ORDER BY target_session_id
