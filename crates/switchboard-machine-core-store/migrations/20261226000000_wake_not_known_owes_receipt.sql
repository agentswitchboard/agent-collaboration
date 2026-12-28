-- Pre-upgrade wake rows saved in `notKnown` had no `receipt` field, so Central never learned
-- that the handover ended without a known outcome. Guard `json_valid` with `CASE` so SQLite
-- cannot evaluate `json_extract` on damaged JSON before checking validity, and set `receipt`
-- to `owed` once on every valid wake row in `notKnown` without a `receipt`.
UPDATE inbox_messages
SET delivery_state_json = json_set(
    delivery_state_json,
    '$.handoff.state.receipt',
    json('{"kind":"owed"}')
)
WHERE (CASE WHEN json_valid(delivery_state_json) THEN
    json_type(delivery_state_json) = 'object'
    AND json_type(delivery_state_json, '$.handoff') = 'object'
    AND json_extract(delivery_state_json, '$.handoff.kind') = 'wake'
    AND json_type(delivery_state_json, '$.handoff.state') = 'object'
    AND json_extract(delivery_state_json, '$.handoff.state.kind') = 'notKnown'
    AND json_extract(delivery_state_json, '$.handoff.state.receipt') IS NULL
ELSE 0 END) = 1;
