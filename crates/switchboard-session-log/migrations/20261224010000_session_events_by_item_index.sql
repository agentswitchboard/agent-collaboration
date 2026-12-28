-- Seek directly to each item's latest event at or before the pin (R52, R53, SQLITE-COST-01).
CREATE INDEX IF NOT EXISTS session_events_by_item
    ON session_events (history_id, item_id, event_number);
