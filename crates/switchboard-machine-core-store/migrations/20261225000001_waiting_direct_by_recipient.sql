-- Close and reconnect drain only this recipient's pending notices, including
-- rows kept before explicit direct handoff states were recorded.
CREATE INDEX inbox_messages_waiting_direct_by_recipient
ON inbox_messages (
    json_extract(message_json, '$.target.machineId'),
    json_extract(message_json, '$.target.sessionId'),
    created_at,
    message_id
)
WHERE json_valid(message_json) = 1
  AND (CASE WHEN json_valid(delivery_state_json) THEN
       json_extract(delivery_state_json, '$.family') = 'direct'
       AND (json_extract(delivery_state_json, '$.handoff.kind') = 'pending'
            OR (json_extract(delivery_state_json, '$.handoff.kind') = 'direct'
                AND json_extract(delivery_state_json, '$.handoff.state.kind') = 'waiting'))
       ELSE 0 END) = 1;
