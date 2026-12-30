SELECT delivery_id, wake_id, occurrence_id, covered_through_at, attempt_count, state_json
FROM automation_wake_deliveries INDEXED BY wake_deliveries_retired_idx
WHERE state = 'retired' AND delivery_id > ?1
ORDER BY delivery_id
LIMIT ?2;
