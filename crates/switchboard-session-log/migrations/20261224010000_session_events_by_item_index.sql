-- The greatest item place reached through this event. A pinned page can start
-- at its own end of the history even after more items have been placed.
ALTER TABLE session_events ADD COLUMN max_item_place INTEGER NOT NULL DEFAULT 0;

-- Seek directly to each item's latest event at or before the pin (R52, R53, SQLITE-COST-01).
CREATE INDEX IF NOT EXISTS session_events_by_item
    ON session_events (history_id, item_id, event_number);
