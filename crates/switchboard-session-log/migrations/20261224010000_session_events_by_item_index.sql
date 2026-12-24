-- The greatest item place reached through this event. A pinned page can start
-- at its own end of the history even after more items have been placed.
ALTER TABLE session_events ADD COLUMN max_item_place INTEGER NOT NULL DEFAULT 0;

-- Seek directly to each item's latest event at or before the pin (R52, R53, SQLITE-COST-01).
CREATE INDEX IF NOT EXISTS session_events_by_item
    ON session_events (history_id, item_id, event_number);

-- Rebuild the waiting list at a pin without visiting unrelated item events (R72).
CREATE INDEX IF NOT EXISTS session_events_commands_by_history
    ON session_events (history_id, event_number)
    WHERE event_kind = 'command';

-- Pinned waiting lists (R72). Each entry points to its original queued event.
-- The prompt and its authority stay in the log, even across pauses and releases.
CREATE TABLE IF NOT EXISTS session_waiting_snapshots (
    snapshot_row_id TEXT PRIMARY KEY NOT NULL, -- UUIDv7.
    history_id TEXT NOT NULL REFERENCES session_histories (history_id),
    event_number INTEGER NOT NULL,
    entries_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (history_id, event_number)
);
