SELECT message_kind, body
FROM mail_messages
WHERE message_id = ?1;
