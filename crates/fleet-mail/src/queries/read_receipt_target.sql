SELECT m.target_machine_id,
       m.target_central_session_id,
       m.message_kind,
       s.current_machine_id,
       s.current_enrollment_id,
       s.attachment_generation,
       s.session_state,
       e.state AS enrollment_state,
       e.ended_at AS enrollment_ended_at
FROM mail_messages m
LEFT JOIN actor_machine_sessions s ON s.central_session_id = m.target_central_session_id
LEFT JOIN login_machine_approvals e ON e.approval_id = s.current_enrollment_id
WHERE m.message_id = ?1
