INSERT INTO automation_wake_deliveries(
    delivery_id, wake_id, occurrence_id, mail_message_id, covered_through_at, state,
    attempt_count, next_retry_at, state_json, handoff_json, created_at, updated_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12);
