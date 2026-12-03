-- Each wake mail message belongs to at most one S4a delivery across all wakes.
-- Indexing mail_message_id directly lets receipt settlement and inline expiry
-- seek the claiming delivery in O(log N) without scanning automation_wake_deliveries
-- or decoding non-S4a / legacy timer wake mail bodies.
CREATE UNIQUE INDEX wake_deliveries_by_mail_message
    ON automation_wake_deliveries(mail_message_id);
