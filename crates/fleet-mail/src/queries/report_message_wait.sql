UPDATE mail_messages
SET wait_reason = ?1, wait_reason_at = ?2
WHERE message_id = ?3 AND target_machine_id = ?4
  AND message_kind = 'direct' AND state = 'delivered'
  AND deadline_settled_at IS NULL
  AND delivery_window_ends_at > ?5 AND delivery_window_ends_at > ?2
  AND (wait_reason_at IS NULL OR wait_reason_at < ?2)
  AND wait_reason IS NOT ?1
