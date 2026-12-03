WITH owner(subject_key, owner_time) AS (
    SELECT delivery_id, next_retry_at
    FROM automation_wake_deliveries
    WHERE state = 'retryable' AND next_retry_at IS NOT NULL
    UNION ALL
    SELECT d.delivery_id, m.delivery_window_ends_at
    FROM automation_wake_deliveries d
    JOIN mail_messages m ON m.message_id = d.mail_message_id
    WHERE d.state = 'dispatching' AND m.message_kind = 'wake'
        AND (m.state = 'queued' OR (m.state = 'cancelled' AND m.failure_reason = 'expired24Hours'))
        AND m.delivery_window_ends_at IS NOT NULL
),
timed AS (
    SELECT subject_key,
        unixepoch(owner_time)*1000+CAST(substr(strftime('%f',owner_time),4,3) AS INTEGER) AS occurrence_ms
    FROM owner
),
effective AS (
    SELECT timed.subject_key, timed.occurrence_ms,
        CASE WHEN attempt.uses_subject_attempt THEN attempt.due_at_ms
             ELSE timed.occurrence_ms END AS due_at_ms
    FROM timed
    LEFT JOIN engine_due_attempt_controls attempt
        ON attempt.machine_kind = 's4a_wake_delivery' AND attempt.subject_key = timed.subject_key
    WHERE attempt.retired IS NULL OR NOT attempt.retired
)
SELECT subject_key AS "subject_key?: String",
       occurrence_ms AS "occurrence_ms!: i64",
       due_at_ms AS "effective_due_ms!: i64"
FROM effective
WHERE due_at_ms <= ?1
ORDER BY due_at_ms, subject_key
LIMIT ?2;
