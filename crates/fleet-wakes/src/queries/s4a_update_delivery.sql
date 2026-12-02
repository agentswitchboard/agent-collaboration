UPDATE automation_wake_deliveries
SET state = ?1, attempt_count = ?2, next_retry_at = ?3, state_json = ?4, updated_at = ?5
WHERE delivery_id = ?6 AND state_json = ?7 AND updated_at = ?8;
