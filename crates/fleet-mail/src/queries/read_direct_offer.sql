SELECT mail_messages.message_id AS "message_id!: String",mail_messages.sender,mail_messages.target_machine_id,mail_messages.target_session,mail_messages.message_kind,mail_messages.body,mail_messages.state,
       mail_messages.failure_reason,mail_messages.source_change_id,mail_messages.recipient_actor,mail_messages.source_workspace_id,mail_messages.source_thread_id,
       mail_messages.created_at,mail_messages.updated_at,mail_messages.delivery_window_ends_at,mail_messages.cancel_due_at,mail_messages.deadline_settled_at,
       mail_messages.still_waiting_due_at,mail_messages.still_waiting_notified_at,
       mail_messages.target_central_session_id,
       ts.current_machine_id AS "resolved_machine_id?: String",
       ts.current_agent_session_id AS "resolved_agent_session_id?: String",
       ts.attachment_generation AS "resolved_attachment_generation?: i64"
FROM mail_messages
LEFT JOIN actor_machine_sessions AS ts ON ts.central_session_id = mail_messages.target_central_session_id
LEFT JOIN login_machine_approvals AS te ON te.approval_id = ts.current_enrollment_id
WHERE mail_messages.message_id=?1
  AND ((mail_messages.target_central_session_id IS NOT NULL AND ts.session_state = 'active' AND te.state = 'enrolled' AND te.ended_at IS NULL AND ts.current_machine_id = ?2)
    OR (mail_messages.target_central_session_id IS NULL AND mail_messages.target_machine_id = ?2))
  AND mail_messages.state='queued' AND mail_messages.message_kind IN ('direct','notice','deliveryOutcome','wake')
  AND (mail_messages.message_kind!='direct' OR (EXISTS (SELECT 1 FROM direct_message_due_candidates AS candidate WHERE candidate.message_id=mail_messages.message_id) AND mail_messages.delivery_window_ends_at > mail_messages.created_at)) AND mail_messages.delivery_window_ends_at > ?3
