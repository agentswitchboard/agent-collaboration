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
),
timed AS (
    SELECT kind, subject_key,
        unixepoch(owner_time)*1000+CAST(substr(strftime('%f',owner_time),4,3) AS INTEGER) AS occurrence_ms
    FROM s4a_owner
)
SELECT MIN(CASE WHEN attempt.uses_subject_attempt THEN attempt.due_at_ms
                ELSE timed.occurrence_ms END) AS "s4a_due_ms?: i64"
FROM timed
LEFT JOIN engine_due_attempt_controls attempt
    ON attempt.machine_kind = timed.kind AND attempt.subject_key = timed.subject_key
WHERE (attempt.retired IS NULL OR NOT attempt.retired)
  AND EXISTS (SELECT 1 FROM signin_provisioned_for_engine)
