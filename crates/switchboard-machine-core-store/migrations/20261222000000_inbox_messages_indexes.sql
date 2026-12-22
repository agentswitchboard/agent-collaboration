-- Partial and expression indexes for inbox custody scans and targeted inbox reads.
-- All predicates guard json_extract with json_valid so corrupt rows stay insertable
-- and remain visible to Rust row decoding for StoreScan::corrupt_rows reporting.

-- 1. Unfinished board notices plus malformed/unknown handoff states (`scan_board_notice_handoffs`).
CREATE INDEX inbox_messages_board_notice_handoffs
ON inbox_messages (created_at, message_id)
WHERE (CASE WHEN json_valid(delivery_state_json) THEN
    COALESCE(
        json_extract(delivery_state_json, '$.handoff.kind')
            NOT IN ('completed', 'notRequired', 'direct', 'wake', 'pending'),
        1
    )
    OR (
        json_extract(delivery_state_json, '$.handoff.kind') = 'pending'
        AND CASE WHEN json_valid(message_json)
            THEN COALESCE(json_extract(message_json, '$.body.kind') = 'notice', 1)
            ELSE 1 END
    )
ELSE 1 END) = 1;

-- 2. Pending handoffs (`pending_handoffs`): pending, waiting/notKnown direct, inconsistent notRequired+payload, or malformed/unknown state.
CREATE INDEX inbox_messages_pending_handoffs
ON inbox_messages (created_at, message_id)
WHERE (CASE WHEN json_valid(delivery_state_json) THEN
    COALESCE(
        json_extract(delivery_state_json, '$.handoff.kind')
            NOT IN ('completed', 'notRequired', 'direct', 'boardNotice', 'wake'),
        1
    )
    OR (
        json_extract(delivery_state_json, '$.handoff.kind') = 'direct'
        AND COALESCE(
            json_extract(delivery_state_json, '$.handoff.state.kind')
                NOT IN ('writing', 'notSeen', 'noticeRefused', 'seen'),
            1
        )
    )
    OR (
        message_json IS NOT NULL
        AND json_extract(delivery_state_json, '$.handoff.kind') = 'notRequired'
    )
ELSE 1 END) = 1;

-- 3. Wake handoffs (`scan_wake_handoffs` via `unfinished_handoff_rows`): wake rows plus malformed/unknown state.
CREATE INDEX inbox_messages_wake_handoffs
ON inbox_messages (created_at, message_id)
WHERE (CASE WHEN json_valid(delivery_state_json) THEN
    json_extract(delivery_state_json, '$.handoff.kind') = 'wake'
    OR (
        json_extract(delivery_state_json, '$.handoff.kind') = 'pending'
        AND CASE WHEN json_valid(message_json)
            THEN COALESCE(json_extract(message_json, '$.body.kind') = 'wake', 1)
            ELSE 1 END
    )
ELSE 1 END) = 1;

-- 4. Waiting direct automatic notices (`scan_waiting_notice_handoffs`, runs every minute).
CREATE INDEX inbox_messages_waiting_direct_notices
ON inbox_messages (created_at, message_id)
WHERE (CASE WHEN json_valid(delivery_state_json) THEN
    json_extract(delivery_state_json, '$.family') IS NOT 'system'
    AND CASE WHEN json_extract(delivery_state_json, '$.handoff.kind') = 'direct' THEN
        COALESCE(
            json_extract(delivery_state_json, '$.handoff.state.kind')
                NOT IN ('writing', 'notKnown', 'notSeen', 'noticeRefused', 'seen'),
            1
        )
    ELSE COALESCE(
            json_extract(delivery_state_json, '$.handoff.kind')
                NOT IN ('completed', 'notRequired'),
            1
        ) END
ELSE 1 END) = 1
AND (CASE WHEN json_valid(message_json) THEN
    json_extract(message_json, '$.body.delivery') IS NOT 'queue'
    AND json_extract(message_json, '$.body.delivery') IS NOT 'steer'
ELSE 1 END) = 1;

-- 5. Unconfirmed receipts (`pending_receipts`).
CREATE INDEX inbox_messages_pending_receipts
ON inbox_messages (created_at, message_id)
WHERE (CASE WHEN json_valid(delivery_state_json)
    THEN json_extract(delivery_state_json, '$.receipt.kind') IS NOT 'confirmed'
    ELSE 1 END) = 1;

-- 6. Owed handoff final receipts (`has_handoff_receipt_owed`).
CREATE INDEX inbox_messages_owed_handoff_receipts
ON inbox_messages (created_at, message_id)
WHERE json_valid(delivery_state_json) = 1
  AND json_extract(delivery_state_json, '$.handoff.state.receipt.kind') = 'owed';

-- 7. Targeted visible direct & wake inbox rows, newest first (`direct_inbox_messages`).
CREATE INDEX inbox_messages_visible_direct_inbox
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
      AND json_extract(delivery_state_json, '$.handoff.state.kind') IN ('notSeen', 'noticeRefused'),
      0
  ) = 0
  AND COALESCE(
      json_extract(delivery_state_json, '$.handoff.kind') = 'wake'
      AND json_extract(delivery_state_json, '$.handoff.state.kind') = 'refused',
      0
  ) = 0;

-- 8. Malformed JSON rows (empty in healthy databases; preserves corrupt_rows reporting without full table scans).
CREATE INDEX inbox_messages_malformed_json
ON inbox_messages (created_at, message_id)
WHERE json_valid(delivery_state_json) = 0
   OR (message_json IS NOT NULL AND json_valid(message_json) = 0);
