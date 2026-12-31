SELECT rowid AS storage_row,target_service_id,target_endpoint_id,target_session_id,
       registration_phase,registration_attachment_json,registration_launch_json,
       central_session_id,central_settlement_json
FROM provider_session_records
WHERE registration_phase IN ('launched','registered')
ORDER BY updated_at_ms,target_session_id
