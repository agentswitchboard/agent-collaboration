SELECT
    'notice_window' AS "kind!: String",
    window_id AS "key!: String",
    due_at AS "stored_time!: String"
FROM mail_notification_windows
UNION ALL
SELECT 'legacy_workspace_drains', workspace_id, drain_due_at
FROM mail_workspace_drains
WHERE drain_due_at IS NOT NULL
