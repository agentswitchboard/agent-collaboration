-- The waiting index is ordered by the deadline and its unique tie breaker.
-- Bound the driving page before looking up destinations, including on a miss.
WITH waiting AS MATERIALIZED (
    SELECT approval_row_id, deadline_ms, request_id
    FROM approval_lifecycle_requests INDEXED BY approval_requests_waiting_deadline
    WHERE record_state = 'waiting' AND organization_id = ?1
      AND ?5 AND (deadline_ms, approval_row_id) > (?6, ?7)
    ORDER BY deadline_ms, approval_row_id
    LIMIT 100
), excluded AS MATERIALIZED (
    SELECT value AS delivery_key FROM json_each(?8)
), owed AS (
    SELECT 1
    FROM approval_lifecycle_requests INDEXED BY approval_requests_owed
    WHERE organization_id = ?1 AND machine_id = ?2 AND enrollment_id = ?3
      AND router_run_id = ?4 AND record_state = 'ended' AND delivery_state = 'owed'
      AND (ended_at IS NULL OR ended_at > ?9)
      AND ('h' || request_id || router_run_id) NOT IN (SELECT delivery_key FROM excluded)
    UNION ALL
    SELECT 1
    FROM waiting AS w
    CROSS JOIN approval_request_destinations AS d INDEXED BY approval_destinations_session
    LEFT JOIN actor_machine_sessions AS s ON s.central_session_id = d.session_id
    LEFT JOIN login_machine_approvals AS e ON e.approval_id = s.current_enrollment_id
    WHERE d.approval_row_id = w.approval_row_id AND d.organization_id = ?1
      AND d.destination_kind = 'parent_session' AND d.first_read_at IS NULL
      AND ((s.session_state = 'active' AND e.state = 'enrolled' AND e.ended_at IS NULL
            AND s.current_machine_id = ?2 AND s.current_enrollment_id = ?3)
        OR (s.central_session_id IS NULL
            AND d.session_machine_id = ?2 AND d.session_enrollment_id = ?3))
      AND ('n' || w.request_id || d.session_id) NOT IN (SELECT delivery_key FROM excluded)
    LIMIT 1
), continuation AS (
    SELECT deadline_ms, approval_row_id FROM waiting
    ORDER BY deadline_ms, approval_row_id LIMIT 1 OFFSET 99
)
SELECT EXISTS(SELECT 1 FROM owed) AS has_debt,
       (SELECT deadline_ms FROM continuation) AS next_deadline,
       (SELECT approval_row_id FROM continuation) AS next_row
