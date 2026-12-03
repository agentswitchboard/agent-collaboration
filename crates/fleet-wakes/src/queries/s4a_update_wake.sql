UPDATE automation_wakes
SET state = ?1, next_due_at = ?2, first_fire_json = ?3, delivery_link_json = ?4,
    finished_reason = ?5, latest_change_id = ?6, updated_at = ?7
WHERE wake_id = ?8 AND wake_kind = 's4a' AND latest_change_id = ?9;
