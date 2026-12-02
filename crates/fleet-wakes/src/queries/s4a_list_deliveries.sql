SELECT delivery_id, wake_id, occurrence_id, mail_message_id, covered_through_at, state,
       attempt_count, next_retry_at, state_json, handoff_json, created_at, updated_at
FROM automation_wake_deliveries INDEXED BY wake_deliveries_by_wake
WHERE wake_id = ?1 AND (?2 IS NULL OR delivery_id > ?2)
ORDER BY delivery_id
LIMIT ?3;
