-- New destination IDs use the stored save time. The extra day protects older
-- IDs minted from a raw clock during upgrade. No waiting row means no notices.
WITH earliest AS MATERIALIZED (
    SELECT min(deadline_ms) - ?4 AS floor_ms
    FROM approval_lifecycle_requests INDEXED BY approval_requests_waiting_deadline
    WHERE record_state = 'waiting' AND deadline_ms IS NOT NULL
), notices AS NOT MATERIALIZED (
    SELECT d.approval_destination_id, r.approval_row_id, d.request_id, d.session_id
    FROM earliest
    CROSS JOIN actor_machine_sessions AS s INDEXED BY actor_machine_sessions_active_by_enrollment
    JOIN login_machine_approvals AS e ON e.approval_id = s.current_enrollment_id
    CROSS JOIN approval_request_destinations AS d INDEXED BY approval_destinations_waiting_parent_session
    CROSS JOIN approval_lifecycle_requests AS r ON r.approval_row_id = d.approval_row_id
    WHERE floor_ms IS NOT NULL
      AND s.current_enrollment_id = ?3 AND s.session_state = 'active' AND s.current_machine_id = ?2
      AND e.state = 'enrolled' AND e.ended_at IS NULL
      AND d.organization_id = ?1 AND d.session_id = s.central_session_id
      AND d.destination_kind = 'parent_session' AND d.first_read_at IS NULL
      AND d.approval_destination_id > max(coalesce(?5, ''), CASE WHEN floor_ms < 0 THEN '' ELSE
          printf('%08x-%04x-7000-8000-000000000000', floor_ms >> 16, floor_ms & 65535) END)
      AND r.organization_id = ?1 AND r.record_state = 'waiting'
)
SELECT approval_destination_id, approval_row_id
FROM notices
ORDER BY approval_destination_id
LIMIT ?6
