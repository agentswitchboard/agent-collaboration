-- A message that no notice reached in time stays readable for the 60 days it is kept.
-- Only a refused message stays out of the recipient's inbox. No row changes here: messages
-- hidden until now are read again through the new index.
DROP INDEX inbox_messages_visible_direct_inbox;

-- Targeted readable direct & wake inbox rows, newest first (`direct_inbox_messages`).
CREATE INDEX inbox_messages_readable_direct_inbox
ON inbox_messages (
    json_extract(message_json, '$.target.machineId'),
    json_extract(message_json, '$.target.sessionId'),
    created_at DESC,
    message_id DESC
)
WHERE json_valid(delivery_state_json) = 1
  AND json_valid(message_json) = 1
  AND json_extract(delivery_state_json, '$.decision.kind') = 'accepted'
  AND json_extract(message_json, '$.body.kind') IN ('direct', 'wake')
  AND COALESCE(
      json_extract(delivery_state_json, '$.handoff.kind') = 'direct'
      AND json_extract(delivery_state_json, '$.handoff.state.kind') = 'noticeRefused',
      0
  ) = 0
  AND COALESCE(
      json_extract(delivery_state_json, '$.handoff.kind') = 'wake'
      AND json_extract(delivery_state_json, '$.handoff.state.kind') = 'refused',
      0
  ) = 0;
