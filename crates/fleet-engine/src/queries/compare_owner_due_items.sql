-- Workerd allows at most five terms per compound SELECT.
WITH timer_rows(kind, subject_key, owner_time, uses_occurrence) AS (
    SELECT 'wake_timer', wake_id, due_at, state = 'active'
    FROM wake_due_candidates
    UNION ALL
    SELECT 'automation_timer', automation_id, next_due_at, state = 'active'
    FROM schedule_due_candidates
    UNION ALL
    SELECT 'direct_message', message_id, cancel_due_at, 1
    FROM mail_messages
    WHERE message_kind = 'direct' AND state IN ('queued', 'delivered') AND cancel_due_at IS NOT NULL
        AND deadline_settled_at IS NULL
    UNION ALL
    SELECT 'system_message_expiry', message_id, delivery_window_ends_at, 1
    FROM mail_messages
    WHERE message_kind IN ('notice', 'deliveryOutcome', 'wake') AND state = 'queued'
        AND delivery_window_ends_at IS NOT NULL
    UNION ALL
    SELECT 'notice_window', window_id, due_at, 1
    FROM mail_notification_windows
),
owner_rows(kind, subject_key, owner_time, uses_occurrence) AS (
    SELECT kind, subject_key, owner_time, uses_occurrence FROM timer_rows
    UNION ALL
    SELECT 'workspace_drain', workspace_id, drain_due_at, 1
    FROM mail_workspace_drains WHERE drain_due_at IS NOT NULL
    UNION ALL
    SELECT 's4a_wake', wake_id,
        CASE WHEN state = 'active' AND next_due_at IS NOT NULL AND next_due_at < expires_at
             THEN next_due_at ELSE expires_at END,
        1
    FROM automation_wakes
    WHERE wake_kind = 's4a' AND state IN ('active', 'paused')
    UNION ALL
    SELECT 's4a_wake_delivery', delivery_id, next_retry_at, 1
    FROM automation_wake_deliveries
    WHERE state = 'retryable' AND next_retry_at IS NOT NULL
    UNION ALL
    SELECT 's4a_wake_delivery', d.delivery_id, m.delivery_window_ends_at, 1
    FROM automation_wake_deliveries d
    JOIN mail_messages m ON m.message_id = d.mail_message_id
    WHERE d.state = 'dispatching' AND m.message_kind = 'wake'
        AND (m.state = 'queued' OR (m.state = 'cancelled' AND m.failure_reason = 'expired24Hours'))
        AND m.delivery_window_ends_at IS NOT NULL
),
owner_millis AS (
    SELECT kind, subject_key, uses_occurrence,
        unixepoch(owner_time)*1000+CAST(substr(strftime('%f',owner_time),4,3) AS INTEGER) AS raw_ms
    FROM owner_rows
    UNION ALL
    SELECT 'approval_request', approval_row_id, 1, deadline_ms
    FROM approval_lifecycle_requests
    WHERE record_state = 'waiting'
    UNION ALL
    SELECT work_kind, subject_key, 1, occurrence_ms FROM s4b_owner_due_times
    UNION ALL
    SELECT work_kind, subject_key, 1, occurrence_ms FROM mcp_owner_due_times
    UNION ALL
    SELECT 's4b_schedule_run', run_id, 1, retention_ms
    FROM (SELECT run_id, unixepoch(substr(json_extract(state_json, '$.expiredAt'), 1, 19) || 'Z') * 1000
        + CASE WHEN substr(json_extract(state_json, '$.expiredAt'), 20, 1) = '.'
            THEN CAST(substr(json_extract(state_json, '$.expiredAt'), 21, 3) AS INTEGER) ELSE 0 END
        + 5184000000 AS retention_ms
          FROM automation_schedule_runs WHERE state = 'start_unconfirmed')
    WHERE retention_ms BETWEEN -9223372036854 AND 9223372036854
),
occurrences AS (
    SELECT kind, subject_key, uses_occurrence,
        CASE WHEN raw_ms BETWEEN -9223372036854 AND 9223372036854 THEN raw_ms ELSE 0 END AS occurrence_ms
    FROM owner_millis
),
owner_timing AS (
    SELECT kind, subject_key, occurrence_ms,
        CASE WHEN uses_occurrence THEN occurrence_ms ELSE 0 END AS base_due_ms
    FROM occurrences
)
SELECT
    owner.kind AS "kind!: String",
    owner.subject_key AS "key?: String",
    owner.occurrence_ms AS "occurrence_ms!: i64",
    owner.base_due_ms AS "base_due_ms!: i64",
    CASE WHEN attempt.retired THEN NULL
         WHEN attempt.uses_subject_attempt THEN attempt.due_at_ms
         ELSE owner.base_due_ms END AS "effective_due_ms?: i64"
FROM owner_timing owner
LEFT JOIN engine_due_attempt_controls attempt
    ON attempt.machine_kind = owner.kind AND attempt.subject_key = owner.subject_key
