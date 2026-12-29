SELECT items.place, items.item_state, events.event_number, events.format_version,
       events.encoding, events.event_kind, events.request_id, events.body
FROM session_items AS items
JOIN session_events AS events ON events.event_id = items.latest_event_id
WHERE items.history_id = ? ORDER BY items.place, items.item_id LIMIT ?
