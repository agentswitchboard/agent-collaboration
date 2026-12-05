SELECT s.central_session_id,
       s.current_machine_id,
       s.current_agent_session_id,
       s.session_state,
       e.state AS enrollment_state,
       e.ended_at AS enrollment_ended_at
FROM actor_machine_sessions AS s
LEFT JOIN login_machine_approvals AS e
    ON e.approval_id = s.current_enrollment_id
WHERE s.current_machine_id = ?1
  AND s.current_agent_session_id = ?2
  AND s.session_state = 'active';
