SELECT central_session_id, machine_id, organization_id, enrollment_id,
       workspace_id, agent_program, endpoint_service_id, endpoint_id,
       agent_session_id, secret_sealed, typeof(secret_sealed) AS secret_class,
       attachment_generation, secret_generation, created_at, updated_at, desired_state, closed_at_ms
FROM session_credentials
WHERE enrollment_id = ? AND desired_state = 'closed'
ORDER BY central_session_id
