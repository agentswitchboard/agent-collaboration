UPDATE workspace_work_log_entries SET body='',text_deleted_at=?1,
text_deleted_by_person_id=?2,updated_at=?1
WHERE entry_id=?3 AND text_deleted_at IS NULL AND text_deleted_by_person_id IS NULL
