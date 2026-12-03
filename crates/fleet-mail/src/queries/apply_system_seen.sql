UPDATE mail_messages SET state='seen', seen_completed_at=?1, updated_at=?2
WHERE message_id=?3 AND target_machine_id=?4 AND message_kind='wake' AND state=?5
  AND failure_reason IS NULL AND seen_completed_at IS NULL
  AND (?5='delivered' OR delivery_window_ends_at > ?2)
