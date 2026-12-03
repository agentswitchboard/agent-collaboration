SELECT state, delivery_window_ends_at
FROM mail_messages
WHERE message_id = ?1 AND message_kind = 'wake'
  AND (state = 'queued' OR (state = 'cancelled' AND failure_reason = 'expired24Hours'));
