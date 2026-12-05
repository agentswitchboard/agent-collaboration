SELECT destination.approval_destination_id, requests.approval_row_id
FROM approval_request_destinations AS destination
JOIN approval_lifecycle_requests AS requests ON requests.approval_row_id = destination.approval_row_id
LEFT JOIN actor_machine_sessions AS s ON s.central_session_id = destination.session_id
LEFT JOIN login_machine_approvals AS e ON e.approval_id = s.current_enrollment_id
WHERE destination.organization_id = ?1 AND requests.organization_id = ?1
  AND destination.destination_kind = 'parent_session'
  AND (
    (s.central_session_id IS NOT NULL
     AND s.session_state = 'active'
     AND e.state = 'enrolled'
     AND e.ended_at IS NULL
     AND s.current_machine_id = ?2
     AND s.current_enrollment_id = ?3)
    OR (s.central_session_id IS NULL
        AND destination.session_machine_id = ?2
        AND destination.session_enrollment_id = ?3)
  )
  AND requests.record_state = 'waiting'
  AND (?4 IS NULL OR destination.approval_destination_id > ?4)
ORDER BY destination.approval_destination_id
LIMIT ?5
