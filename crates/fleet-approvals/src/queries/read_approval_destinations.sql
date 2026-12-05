SELECT d.approval_destination_id, d.approval_row_id, d.organization_id, d.request_id,
       d.destination_kind,
       COALESCE(s.current_machine_id, d.session_machine_id) AS session_machine_id,
       COALESCE(s.current_enrollment_id, d.session_enrollment_id) AS session_enrollment_id,
       d.session_id, d.raised_notice_at, d.position, d.first_read_at, d.created_at, d.updated_at
FROM approval_request_destinations AS d
LEFT JOIN actor_machine_sessions AS s
    ON d.destination_kind = 'parent_session' AND s.central_session_id = d.session_id
WHERE d.approval_row_id = ?1
ORDER BY d.position
