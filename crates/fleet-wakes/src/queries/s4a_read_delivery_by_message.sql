SELECT delivery_id, wake_id, occurrence_id, mail_message_id, covered_through_at, state,
       attempt_count, next_retry_at, state_json, handoff_json, created_at, updated_at
FROM automation_wake_deliveries
WHERE wake_id = (
        SELECT json_extract(body, '$.wakeId') FROM mail_messages
        WHERE message_id = ?1 AND message_kind = 'wake'
    )
  AND mail_message_id = ?1;
