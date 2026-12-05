SELECT wake_id, target, due_at, text, state, created_at, updated_at, wake_kind, created_by,
       delivery_mode, generation_guard, timing_rule, expires_at, next_due_at, first_fire_json,
       delivery_link_json, finished_reason, latest_change_id, target_machine_id,
       target_session_id, created_by_key, target_central_session_id
FROM automation_wakes INDEXED BY s4a_wakes_by_id
WHERE wake_kind = 's4a'
  AND wake_id > ?1
  AND (?2 IS NULL OR state = ?2)
  AND (?3 IS NULL OR (target_machine_id = ?3 AND target_session_id = ?4)
       OR (?9 IS NOT NULL AND target_central_session_id = ?9))
  AND (?5 IS NULL OR created_by_key = ?5
       OR (target_machine_id = ?6 AND target_session_id = ?7)
       OR (?8 IS NOT NULL AND target_central_session_id = ?8))
ORDER BY wake_id
LIMIT ?10;
