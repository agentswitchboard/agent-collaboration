SELECT a.automation_id FROM login_machine_approvals e INDEXED BY machine_approvals_enrolled
 CROSS JOIN actor_machine_sessions s INDEXED BY actor_machine_sessions_active_by_enrollment
 CROSS JOIN automation_schedules a INDEXED BY s4b_catch_up_by_anchor
 WHERE e.machine_id=?1 AND e.state='enrolled' AND e.ended_at IS NULL
 AND s.current_enrollment_id=e.approval_id AND s.current_machine_id=?1 AND s.session_state='active' AND a.target_central_session_id=s.central_session_id
 AND a.automation_id>?2 AND a.schedule_kind='s4b' AND a.state='active' AND a.catch_up_on_reconnect=1
 ORDER BY a.automation_id LIMIT 64
