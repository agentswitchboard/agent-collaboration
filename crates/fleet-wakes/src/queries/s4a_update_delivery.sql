UPDATE automation_wake_deliveries
SET state = ?1, attempt_count = ?2, next_retry_at = ?3, state_json = ?4, covered_through_at = ?5,
    updated_at = ?6
WHERE delivery_id = ?7 AND state_json = ?8 AND updated_at = ?9;
