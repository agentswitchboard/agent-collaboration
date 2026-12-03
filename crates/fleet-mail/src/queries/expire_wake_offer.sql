UPDATE mail_messages SET state='cancelled', failure_reason=?1, updated_at=?2
WHERE message_id=?3 AND message_kind='wake' AND state='queued' AND failure_reason IS NULL
  AND delivery_window_ends_at IS NOT NULL AND delivery_window_ends_at <= ?4
