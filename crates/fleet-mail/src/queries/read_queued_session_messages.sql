SELECT message_id
FROM mail_messages
WHERE target_central_session_id = ?1
  AND state = 'queued'
  AND message_kind IN ('direct', 'notice', 'deliveryOutcome', 'wake')
  AND (delivery_window_ends_at IS NULL OR delivery_window_ends_at > ?2)
ORDER BY created_at, message_id
LIMIT 100
