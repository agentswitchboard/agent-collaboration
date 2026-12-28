-- Seek the last turn boundary at a pin, including when the turn has no items.
CREATE INDEX session_events_by_turn_boundary ON session_events (history_id, event_number)
WHERE event_kind IN ('turnStarted', 'turnEnded', 'turnInterrupted');
