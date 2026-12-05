SELECT wake_id, target, due_at, text, state, created_at, updated_at, wake_kind, created_by,
       delivery_mode, generation_guard, timing_rule, expires_at, next_due_at, first_fire_json,
       delivery_link_json, finished_reason, latest_change_id, target_machine_id,
       target_session_id, created_by_key, target_central_session_id
FROM automation_wakes
WHERE wake_id = ?1 AND wake_kind = 's4a';
