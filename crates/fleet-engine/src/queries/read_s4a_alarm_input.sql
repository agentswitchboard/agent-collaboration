WITH s4a_owner(kind, subject_key, owner_time) AS (
    SELECT 's4a_wake', wake_id,
        CASE WHEN state = 'active' AND next_due_at IS NOT NULL AND next_due_at < expires_at
             THEN next_due_at ELSE expires_at END
    FROM automation_wakes
    WHERE wake_kind = 's4a' AND state IN ('active', 'paused')
    UNION ALL
    SELECT 's4a_wake_delivery', delivery_id, next_retry_at
    FROM automation_wake_deliveries
    WHERE state = 'retryable' AND next_retry_at IS NOT NULL
    UNION ALL
    SELECT 's4a_wake_delivery', d.delivery_id, m.delivery_window_ends_at
    FROM automation_wake_deliveries d
    JOIN mail_messages m ON m.message_id = d.mail_message_id
    WHERE d.state = 'dispatching' AND m.message_kind = 'wake'
        AND (m.state = 'queued' OR (m.state = 'cancelled' AND m.failure_reason = 'expired24Hours'))
        AND m.delivery_window_ends_at IS NOT NULL
),
timed AS (
    SELECT kind, subject_key,
        unixepoch(owner_time)*1000+CAST(substr(strftime('%f',owner_time),4,3) AS INTEGER) AS occurrence_ms
    FROM s4a_owner
),
-- A kind whose source is backing off contributes its source's next try instead of its items,
-- as each kind's engine due view does.
source_attempt(kind, due_at_ms) AS (
    SELECT subject_key, due_at_ms FROM engine_due_attempt_controls
    WHERE machine_kind = 'engine_source' AND subject_key IN ('s4a_wake', 's4a_wake_delivery')
),
candidates(due_ms) AS (
    SELECT CASE WHEN attempt.uses_subject_attempt THEN attempt.due_at_ms
                ELSE timed.occurrence_ms END
    FROM timed
    LEFT JOIN engine_due_attempt_controls attempt
        ON attempt.machine_kind = timed.kind AND attempt.subject_key = timed.subject_key
    WHERE (attempt.retired IS NULL OR NOT attempt.retired)
        AND NOT EXISTS (SELECT 1 FROM source_attempt s WHERE s.kind = timed.kind)
    UNION ALL
    SELECT due_at_ms FROM source_attempt
)
SELECT MIN(due_ms) AS "s4a_due_ms?: i64"
FROM candidates
WHERE EXISTS (SELECT 1 FROM signin_provisioned_for_engine)
