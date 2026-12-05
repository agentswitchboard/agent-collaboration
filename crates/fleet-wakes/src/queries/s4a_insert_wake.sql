INSERT INTO automation_wakes(
    wake_id, target, due_at, text, state, created_at, updated_at, wake_kind, created_by,
    delivery_mode, generation_guard, timing_rule, expires_at, next_due_at, first_fire_json,
    delivery_link_json, finished_reason, latest_change_id, target_machine_id,
    target_session_id, created_by_key, target_central_session_id)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 's4a', ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
        ?18, ?19, ?20, ?21);
