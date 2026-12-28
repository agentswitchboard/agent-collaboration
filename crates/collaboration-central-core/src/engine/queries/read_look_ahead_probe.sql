-- The test fixture's timers live beside the production due table.
SELECT 1 AS runnable
FROM engine_probe_due_rows d
LEFT JOIN engine_due_attempt_controls a
    ON a.machine_kind = 'engine_probe' AND a.subject_key = d.subject_key
WHERE d.is_subject = 1 AND d.due_at_ms <= ?2
    AND (a.due_at_ms IS NULL OR a.due_at_ms <= ?1)
    AND NOT EXISTS (
        SELECT 1 FROM engine_due_attempt_controls source
        WHERE source.machine_kind = 'engine_source' AND source.subject_key = 'engine_probe'
            AND (source.retired = 1 OR source.due_at_ms > ?1)
    )
LIMIT 1
