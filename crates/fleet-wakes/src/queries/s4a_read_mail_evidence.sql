SELECT message_kind, state, failure_reason, seen_completed_at
FROM mail_messages
WHERE message_id = ?1;
