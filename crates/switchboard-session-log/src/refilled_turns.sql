UPDATE session_turns SET turn_state = 'ended', closed_event_id = ?, updated_at = ?
WHERE history_id = ? AND turn_state = 'interrupted' AND EXISTS (
    SELECT 1 FROM session_events e
    WHERE e.event_id = session_turns.started_event_id
      AND e.history_id = session_turns.history_id
      AND e.event_number >= (
          SELECT e2.event_number
          FROM session_turns t2
          JOIN session_events e2 ON e2.event_id = t2.started_event_id
          WHERE t2.history_id = ? AND t2.turn_id = ?
      )
)
