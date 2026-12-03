SELECT delivery_id, wake_id, occurrence_id, mail_message_id, covered_through_at, state,
       attempt_count, next_retry_at, state_json, handoff_json, created_at, updated_at
FROM automation_wake_deliveries
WHERE wake_id = ?1 AND mail_message_id = ?2;
