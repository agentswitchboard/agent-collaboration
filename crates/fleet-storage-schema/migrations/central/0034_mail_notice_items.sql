-- Indexed side table for queued notice items so thread/recipient cancellations
-- seek matching notices directly without scanning all queued org notices (D167 R0-5a).
CREATE TABLE mail_notice_items (
    notice_item_id TEXT PRIMARY KEY,
    message_id TEXT NOT NULL REFERENCES mail_messages(message_id),
    recipient_actor TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    thread_id TEXT,
    change_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX mail_notice_items_message_change
    ON mail_notice_items(message_id, workspace_id, change_id);
CREATE INDEX mail_notice_items_by_thread
    ON mail_notice_items(workspace_id, thread_id, recipient_actor, message_id)
    WHERE thread_id IS NOT NULL;
