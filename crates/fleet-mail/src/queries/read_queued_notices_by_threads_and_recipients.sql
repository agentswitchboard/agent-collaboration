SELECT m.message_id, m.sender, m.target_machine_id, m.target_session,
       m.message_kind, m.body, m.state, m.failure_reason,
       m.source_change_id, m.recipient_actor, m.source_workspace_id,
       m.source_thread_id, m.created_at, m.updated_at
FROM mail_messages m
WHERE m.message_id IN (
    SELECT DISTINCT i.message_id
    FROM mail_notice_items i
    WHERE i.workspace_id = ?1
      AND i.thread_id IS NOT NULL
      AND i.thread_id IN (SELECT value FROM json_each(?2))
      AND i.recipient_actor IN (SELECT value FROM json_each(?3))
)
  AND m.message_kind = 'notice'
  AND m.state = 'queued'
ORDER BY m.message_id
