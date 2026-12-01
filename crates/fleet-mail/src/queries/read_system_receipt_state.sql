SELECT state, failure_reason, delivery_window_ends_at FROM mail_messages
WHERE message_id=? AND target_machine_id=? AND message_kind=?
