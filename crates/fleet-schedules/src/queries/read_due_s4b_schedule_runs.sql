WITH owner AS (
    SELECT run_id AS subject_key, CASE state
        WHEN 'due' THEN due_at
        WHEN 'retrying' THEN json_extract(state_json, '$.nextRetryAt')
        WHEN 'running' THEN json_extract(state_json, '$.timeoutAt') END AS owner_time
    FROM automation_schedule_runs
    WHERE state IN ('due', 'retrying', 'running')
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
        ON attempt.machine_kind = 's4b_schedule_run' AND attempt.subject_key = timed.subject_key
    WHERE attempt.retired IS NULL OR NOT attempt.retired
)
SELECT subject_key AS "subject_key?: String",
       occurrence_ms AS "occurrence_ms!: i64",
       due_at_ms AS "effective_due_ms!: i64"
FROM effective
WHERE due_at_ms <= ?1
ORDER BY due_at_ms, subject_key
LIMIT ?2;
