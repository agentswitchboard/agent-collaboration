WITH timed AS (
    SELECT subject_key, occurrence_ms FROM s4b_owner_due_times
    WHERE work_kind = 's4b_schedule_run'
    UNION ALL
    SELECT run_id, unixepoch(substr(json_extract(state_json, '$.expiredAt'), 1, 19) || 'Z') * 1000
        + CASE WHEN substr(json_extract(state_json, '$.expiredAt'), 20, 1) = '.'
            THEN CAST(substr(json_extract(state_json, '$.expiredAt'), 21, 3) AS INTEGER) ELSE 0 END
        + 5184000000
    FROM automation_schedule_runs WHERE state = 'start_unconfirmed'
),
effective AS (
    SELECT timed.subject_key, timed.occurrence_ms,
        CASE WHEN attempt.uses_subject_attempt THEN attempt.due_at_ms
             ELSE timed.occurrence_ms END AS due_at_ms
    FROM timed
    LEFT JOIN engine_due_attempt_controls attempt
        ON attempt.machine_kind = 's4b_schedule_run' AND attempt.subject_key = timed.subject_key
    WHERE attempt.retired IS NULL OR NOT attempt.retired
)
SELECT subject_key AS "subject_key?: String",
       occurrence_ms AS "occurrence_ms!: i64",
       due_at_ms AS "effective_due_ms!: i64"
FROM effective
WHERE occurrence_ms BETWEEN -9223372036854 AND 9223372036854 AND due_at_ms <= ?1
ORDER BY due_at_ms, subject_key
LIMIT ?2;
