SELECT state, delivered_arrived_at, updated_at
FROM mail_messages
WHERE message_id = ?1;
