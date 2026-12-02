SELECT wake_id, target, due_at, text, state, created_at, updated_at, wake_kind, created_by,
       delivery_mode, generation_guard, timing_rule, expires_at, next_due_at, first_fire_json,
       delivery_link_json, finished_reason, latest_change_id
FROM automation_wakes INDEXED BY s4a_wakes_by_id
WHERE wake_kind = 's4a'
  AND (?1 IS NULL OR wake_id > ?1)
  AND (?2 IS NULL OR state = ?2)
  AND (?3 IS NULL OR target = ?3)
  AND (?4 IS NULL OR created_by = ?4 OR target = ?5)
ORDER BY wake_id
LIMIT ?6;
