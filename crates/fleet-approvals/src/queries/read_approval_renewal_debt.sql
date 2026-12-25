-- Answers owed to this run, then notices owed to this Mac's own active sessions.
-- Reconnect recovery also covers parents missing from actor_machine_sessions.
-- The floor allows one day of clock rollback at mint time. A larger jump can
-- hide a notice here, but it stays owed, listed and recoverable on reconnect.
WITH excluded AS MATERIALIZED (
    SELECT value AS delivery_key FROM json_each(?6)
)
SELECT EXISTS(
    SELECT 1
    FROM approval_lifecycle_requests INDEXED BY approval_requests_owed
    WHERE organization_id = ?1 AND machine_id = ?2 AND enrollment_id = ?3
      AND router_run_id = ?4 AND record_state = 'ended' AND delivery_state = 'owed'
      AND (ended_at IS NULL OR ended_at > ?7)
      AND ('h' || request_id || router_run_id) NOT IN (SELECT delivery_key FROM excluded)
) OR EXISTS(
    SELECT 1
    FROM actor_machine_sessions AS s INDEXED BY actor_machine_sessions_active_by_enrollment
    JOIN login_machine_approvals AS e ON e.approval_id = s.current_enrollment_id
    CROSS JOIN approval_request_destinations AS d INDEXED BY approval_destinations_waiting_parent_session
    CROSS JOIN approval_lifecycle_requests AS r ON r.approval_row_id = d.approval_row_id
    WHERE ?5 AND s.current_enrollment_id = ?3 AND s.session_state = 'active' AND s.current_machine_id = ?2
      AND e.state = 'enrolled' AND e.ended_at IS NULL
      AND d.organization_id = ?1 AND d.session_id = s.central_session_id
      AND d.destination_kind = 'parent_session' AND d.approval_destination_id > ?8
      AND d.first_read_at IS NULL AND r.record_state = 'waiting'
      AND ('n' || d.request_id || d.session_id) NOT IN (SELECT delivery_key FROM excluded)
) AS has_debt
