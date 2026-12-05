SELECT requests.approval_row_id, requests.organization_id, requests.machine_id, requests.enrollment_id,
       requests.router_run_id, requests.request_id, requests.record_state, requests.ended_at
FROM approval_request_destinations AS destination INDEXED BY approval_destinations_parent_session_id
LEFT JOIN actor_machine_sessions AS parent_session ON parent_session.central_session_id = destination.session_id
CROSS JOIN approval_lifecycle_requests AS requests
WHERE destination.organization_id = ?1
  AND destination.request_id = ?2
  AND destination.destination_kind = 'parent_session'
  AND destination.session_id = ?5
  AND COALESCE(parent_session.current_machine_id, destination.session_machine_id) = ?3
  AND COALESCE(parent_session.current_enrollment_id, destination.session_enrollment_id) = ?4
  AND requests.approval_row_id = destination.approval_row_id
  AND requests.organization_id = destination.organization_id
