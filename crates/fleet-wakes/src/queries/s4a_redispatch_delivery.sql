UPDATE automation_wake_deliveries
SET state = ?1, attempt_count = ?2, next_retry_at = ?3, state_json = ?4, mail_message_id = ?5,
    handoff_json = ?6, updated_at = ?7
WHERE delivery_id = ?8 AND state_json = ?9 AND updated_at = ?10;
