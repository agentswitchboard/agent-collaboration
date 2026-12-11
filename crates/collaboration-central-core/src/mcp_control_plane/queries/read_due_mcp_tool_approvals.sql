WITH effective AS (
    SELECT timed.subject_key, timed.occurrence_ms,
        CASE WHEN attempt.uses_subject_attempt THEN attempt.due_at_ms
             ELSE timed.occurrence_ms END AS due_at_ms
    FROM mcp_owner_due_times timed
    LEFT JOIN engine_due_attempt_controls attempt
        ON attempt.machine_kind = 'mcp_tool_approval' AND attempt.subject_key = timed.subject_key
    WHERE timed.work_kind = 'mcp_tool_approval'
        AND (attempt.retired IS NULL OR NOT attempt.retired)
)
SELECT subject_key AS "subject_key?: String",
       occurrence_ms AS "occurrence_ms!: i64",
       due_at_ms AS "effective_due_ms!: i64"
FROM effective
WHERE occurrence_ms BETWEEN -9223372036854 AND 9223372036854 AND due_at_ms <= ?1
ORDER BY due_at_ms, subject_key
LIMIT ?2;
