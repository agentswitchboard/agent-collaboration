-- Index remote-reply lookup by agent turn/input id and ordered turn items (T-0334).
CREATE INDEX session_turns_by_agent_turn
    ON session_turns (history_id, agent_turn_id)
    WHERE agent_turn_id IS NOT NULL;
CREATE INDEX session_items_by_turn
    ON session_items (history_id, turn_id, place)
    WHERE turn_id IS NOT NULL;

CREATE INDEX session_turns_interrupted
    ON session_turns (history_id, started_event_id)
    WHERE turn_state = 'interrupted';

-- Keep the event positions beside their IDs so a pinned read can seek each range.
ALTER TABLE approval_waits ADD COLUMN opened_event_number INTEGER;
ALTER TABLE approval_waits ADD COLUMN closed_event_number INTEGER;

UPDATE approval_waits
SET opened_event_number = (
        SELECT event_number FROM session_events WHERE event_id = approval_waits.opened_event_id
    ),
    closed_event_number = (
        SELECT event_number FROM session_events WHERE event_id = approval_waits.closed_event_id
    );

CREATE INDEX approval_waits_still_open
    ON approval_waits (history_id, opened_event_number, private_ref)
    WHERE closed_event_number IS NULL;
CREATE INDEX approval_waits_closed_after
    ON approval_waits (history_id, closed_event_number, opened_event_number, private_ref)
    WHERE closed_event_number IS NOT NULL;
