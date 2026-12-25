-- Find the open windows affected by resolving a thread or cancelling a member's notices.
CREATE INDEX notification_window_items_by_thread
    ON mail_notification_window_items(workspace_id, thread_id, window_id)
    WHERE thread_id IS NOT NULL;

-- Find fractional deadlines that need a retry lookup when choosing the next alarm.
CREATE INDEX engine_due_entries_fractional
    ON engine_due_entries(work_kind, subject_key)
    WHERE typeof(effective_due_ms) = 'real';
