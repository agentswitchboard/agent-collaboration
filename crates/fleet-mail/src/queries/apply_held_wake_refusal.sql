UPDATE mail_messages SET state='failed', failure_reason=?1, updated_at=?2
WHERE message_id=?3 AND target_machine_id=?4 AND message_kind='wake' AND state='delivered'
  AND failure_reason IS NULL AND seen_completed_at IS NULL
