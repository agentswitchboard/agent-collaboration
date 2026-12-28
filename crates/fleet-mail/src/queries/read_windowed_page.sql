WITH candidates AS (
    SELECT message_id, sender, target_machine_id, target_session, message_kind, body, state,
           failure_reason, source_change_id, recipient_actor, source_workspace_id, source_thread_id,
           created_at, updated_at, delivery_window_ends_at, cancel_due_at, deadline_settled_at,
           still_waiting_due_at, still_waiting_notified_at,
           target_central_session_id, resolved_machine_id, resolved_agent_session_id,
           resolved_attachment_generation
    FROM (
        SELECT m.message_id, m.sender, m.target_machine_id, m.target_session, m.message_kind,
               m.body, m.state, m.failure_reason, m.source_change_id, m.recipient_actor,
               m.source_workspace_id, m.source_thread_id, m.created_at, m.updated_at,
               m.delivery_window_ends_at, m.cancel_due_at, m.deadline_settled_at,
               m.still_waiting_due_at, m.still_waiting_notified_at,
               m.target_central_session_id,
               ts.current_machine_id AS resolved_machine_id,
               ts.current_agent_session_id AS resolved_agent_session_id,
               ts.attachment_generation AS resolved_attachment_generation
        FROM actor_machine_sessions AS ts
        JOIN login_machine_approvals AS te ON te.approval_id = ts.current_enrollment_id
        JOIN mail_messages AS m ON m.target_central_session_id = ts.central_session_id
        WHERE ts.current_machine_id = ?1 AND ts.session_state = 'active'
          AND te.state = 'enrolled' AND te.ended_at IS NULL
          AND m.target_central_session_id IS NOT NULL
          AND (?6 IS NULL OR ts.central_session_id = ?6)
          AND m.state = 'queued' AND m.message_kind IN ('direct','notice','deliveryOutcome','wake')
          AND m.delivery_window_ends_at > ?2
          AND (m.message_kind != 'direct' OR (m.delivery_window_ends_at > m.created_at AND EXISTS (
              SELECT 1 FROM direct_message_due_candidates AS candidate WHERE candidate.message_id = m.message_id
          )))
          AND (m.created_at, m.message_id) > (COALESCE(?3, ''), COALESCE(?4, ''))
        ORDER BY m.created_at, m.message_id LIMIT ?5
    )
    UNION ALL
    SELECT message_id, sender, target_machine_id, target_session, message_kind, body, state,
           failure_reason, source_change_id, recipient_actor, source_workspace_id, source_thread_id,
           created_at, updated_at, delivery_window_ends_at, cancel_due_at, deadline_settled_at,
           still_waiting_due_at, still_waiting_notified_at,
           target_central_session_id, resolved_machine_id, resolved_agent_session_id,
           resolved_attachment_generation
    FROM (
        SELECT m.message_id, m.sender, m.target_machine_id, m.target_session, m.message_kind,
               m.body, m.state, m.failure_reason, m.source_change_id, m.recipient_actor,
               m.source_workspace_id, m.source_thread_id, m.created_at, m.updated_at,
               m.delivery_window_ends_at, m.cancel_due_at, m.deadline_settled_at,
               m.still_waiting_due_at, m.still_waiting_notified_at,
               m.target_central_session_id,
               NULL AS resolved_machine_id,
               NULL AS resolved_agent_session_id,
               NULL AS resolved_attachment_generation
        FROM mail_messages AS m
        WHERE ?6 IS NULL AND m.target_central_session_id IS NULL AND m.target_machine_id = ?1
          AND m.state = 'queued' AND m.message_kind IN ('direct','notice','deliveryOutcome','wake')
          AND m.delivery_window_ends_at > ?2
          AND (m.message_kind != 'direct' OR (m.delivery_window_ends_at > m.created_at AND EXISTS (
              SELECT 1 FROM direct_message_due_candidates AS candidate WHERE candidate.message_id = m.message_id
          )))
          AND (m.created_at, m.message_id) > (COALESCE(?3, ''), COALESCE(?4, ''))
        ORDER BY m.created_at, m.message_id LIMIT ?5
    )
)
SELECT message_id AS "message_id!: String", sender, target_machine_id, target_session, message_kind, body, state,
       failure_reason, source_change_id, recipient_actor, source_workspace_id, source_thread_id,
       created_at, updated_at, delivery_window_ends_at, cancel_due_at, deadline_settled_at,
           still_waiting_due_at, still_waiting_notified_at,
       target_central_session_id, resolved_machine_id AS "resolved_machine_id?: String",
       resolved_agent_session_id AS "resolved_agent_session_id?: String",
       resolved_attachment_generation AS "resolved_attachment_generation?: i64"
FROM candidates
ORDER BY created_at, message_id LIMIT ?5
