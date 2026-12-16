SELECT m.message_id AS message_id,
       m.sender AS sender,
       s.current_machine_id AS target_machine_id,
       json_object('machineId', s.current_machine_id, 'sessionId', s.current_agent_session_id) AS target_session,
       m.message_kind AS message_kind,
       m.body AS body,
       m.state AS state,
       m.failure_reason AS failure_reason,
       m.source_change_id AS source_change_id,
       m.recipient_actor AS recipient_actor,
       m.source_workspace_id AS source_workspace_id,
       m.source_thread_id AS source_thread_id,
       m.created_at AS created_at,
       m.updated_at AS updated_at
FROM actor_machine_sessions AS s
JOIN mail_messages AS m ON m.target_central_session_id = s.central_session_id
WHERE s.current_machine_id = ?1
  AND s.current_agent_session_id = ?2
  AND m.target_central_session_id IS NOT NULL
  AND m.state = 'queued'
  AND (m.message_kind != 'direct' OR m.deadline_settled_at IS NULL)
UNION ALL
SELECT m.message_id AS message_id,
       m.sender AS sender,
       m.target_machine_id AS target_machine_id,
       m.target_session AS target_session,
       m.message_kind AS message_kind,
       m.body AS body,
       m.state AS state,
       m.failure_reason AS failure_reason,
       m.source_change_id AS source_change_id,
       m.recipient_actor AS recipient_actor,
       m.source_workspace_id AS source_workspace_id,
       m.source_thread_id AS source_thread_id,
       m.created_at AS created_at,
       m.updated_at AS updated_at
FROM mail_messages AS m
WHERE m.target_central_session_id IS NULL
  AND m.target_machine_id = ?1
  AND m.state = 'queued'
  AND (m.message_kind != 'direct' OR m.deadline_settled_at IS NULL)
ORDER BY message_id
