-- Is one timer of these kinds due by the horizon ?3 and allowed to run at ?2?
-- A source or a timer that waits for its own retry does not count. Each kind
-- looks at its first ?4 entries only: the alarm covers whatever lies behind.
SELECT 1 AS runnable
FROM json_each(?1) k
WHERE NOT EXISTS (
    SELECT 1 FROM engine_due_attempt_controls source
    WHERE source.machine_kind = 'engine_source' AND source.subject_key = k.value
        AND (source.retired = 1 OR source.due_at_ms > ?2)
)
AND EXISTS (
    SELECT 1 FROM (
        SELECT d.work_kind, d.subject_key
        FROM engine_due_entries d INDEXED BY engine_due_entries_seek
        WHERE d.work_kind = k.value AND d.entry_role = 'item' AND d.effective_due_ms <= ?3
            AND typeof(d.subject_key) = 'text'
        ORDER BY d.effective_due_ms, d.subject_key
        LIMIT ?4
    ) soon
    LEFT JOIN engine_due_attempt_controls a
        ON a.machine_kind = soon.work_kind AND a.subject_key = soon.subject_key
    WHERE COALESCE(a.retired, 0) = 0 AND (a.due_at_ms IS NULL OR a.due_at_ms <= ?2)
)
LIMIT 1
