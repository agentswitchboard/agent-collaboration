INSERT INTO mail_notice_items (
    notice_item_id, message_id, recipient_actor, workspace_id, thread_id, change_id, created_at, updated_at
)
SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8
WHERE EXISTS (
    SELECT 1 FROM mail_messages
    WHERE message_id = ?2 AND message_kind = 'notice' AND state = 'queued'
)
ON CONFLICT(message_id, workspace_id, change_id) DO NOTHING
