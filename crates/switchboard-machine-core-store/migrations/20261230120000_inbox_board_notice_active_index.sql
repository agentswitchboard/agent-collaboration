-- Keep routing and basic envelope checks in the index. A minute pass reads no notice text.
DROP INDEX inbox_messages_board_notice_handoffs;
CREATE INDEX inbox_messages_board_notice_handoffs ON inbox_messages (
    created_at, message_id,
    CASE WHEN json_valid(message_json) THEN json_extract(message_json, '$.target.machineId') END,
    CASE WHEN json_valid(message_json) THEN json_extract(message_json, '$.target.sessionId') END,
    CASE WHEN json_valid(message_json) THEN
        json_extract(message_json, '$.body.kind') = 'notice'
        AND json_extract(message_json, '$.messageId') = message_id
        AND json_array_length(message_json, '$.body.items') > 0
    ELSE 0 END
)
WHERE (CASE WHEN json_valid(delivery_state_json) THEN
    CASE json_extract(delivery_state_json, '$.handoff.kind')
        WHEN 'pending' THEN CASE WHEN json_valid(message_json)
            THEN COALESCE(json_extract(message_json, '$.body.kind') = 'notice', 1)
            ELSE 1 END
        WHEN 'boardNotice' THEN CASE WHEN json_valid(message_json) THEN
            json_extract(delivery_state_json, '$.family') IS NOT 'system'
            OR json_extract(delivery_state_json, '$.decision.kind') IS NOT 'accepted'
            OR json_extract(message_json, '$.body.kind') IS NOT 'notice'
            OR COALESCE(json_array_length(message_json, '$.body.items'), 0) = 0
            OR COALESCE(json_extract(delivery_state_json, '$.handoff.state.kind')
                NOT IN ('notKnown', 'expired'), 1)
            ELSE 1 END
        WHEN 'completed' THEN 0 WHEN 'notRequired' THEN 0
        WHEN 'direct' THEN 0 WHEN 'wake' THEN 0
        ELSE 1 END
    ELSE 1 END) = 1;
