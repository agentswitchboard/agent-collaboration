-- The same alarm candidates as read_indexed_alarm_inputs.sql, restricted
-- before taking a minimum. Older overdue work must not mask a new deadline.
SELECT 1 AS newly_due
FROM json_each(?1) k
WHERE EXISTS (SELECT 1 FROM signin_provisioned_for_engine)
AND COALESCE((
    -- A source control with a matching attempt replaces all of its items.
    SELECT CASE WHEN a.retired = 1 THEN 0 ELSE
        (CASE WHEN typeof(d.effective_due_ms) = 'integer'
                AND d.effective_due_ms BETWEEN -9223372036854 AND 9223372036854
            THEN d.effective_due_ms ELSE COALESCE(a.due_at_ms, 0) END)
        BETWEEN ?2 + 1 AND ?3 END
    FROM engine_due_entries d
    JOIN engine_due_attempt_controls a
        ON a.machine_kind = 'engine_source' AND a.subject_key = d.work_kind
    WHERE d.work_kind = k.value AND d.entry_role = 'source_control' AND d.subject_key = k.value
), EXISTS (
    SELECT 1 FROM engine_due_entries d INDEXED BY engine_due_entries_seek
    LEFT JOIN engine_due_attempt_controls a
        ON d.work_kind IN ('notice_window', 'workspace_drain')
        AND a.machine_kind = d.work_kind AND a.subject_key = d.subject_key
    WHERE d.work_kind = k.value AND d.entry_role = 'item'
        AND d.effective_due_ms > ?2 AND d.effective_due_ms <= ?3
        AND typeof(d.subject_key) = 'text' AND COALESCE(a.retired, 0) = 0
        AND (typeof(d.effective_due_ms) = 'integer'
            OR (d.work_kind IN ('notice_window', 'workspace_drain')
                AND typeof(d.effective_due_ms) = 'real' AND COALESCE(a.uses_subject_attempt, 0) = 0))
    UNION ALL
    -- A damaged fractional time wakes at the later of the retry and
    -- the first whole millisecond that includes it.
    SELECT 1 FROM engine_due_entries d INDEXED BY engine_due_entries_fractional
    CROSS JOIN engine_due_attempt_controls a
        ON a.machine_kind = d.work_kind AND a.subject_key = d.subject_key
    WHERE k.value IN ('notice_window', 'workspace_drain')
        AND d.work_kind = k.value AND d.entry_role = 'item' AND typeof(d.subject_key) = 'text'
        AND typeof(d.effective_due_ms) = 'real'
        AND d.effective_due_ms BETWEEN -9223372036854 AND 9223372036854
        AND a.uses_subject_attempt = 1 AND COALESCE(a.retired, 0) = 0
        AND MAX(d.effective_due_ms, COALESCE(a.due_at_ms, 0)) > ?2
        AND MAX(d.effective_due_ms, COALESCE(a.due_at_ms, 0)) <= ?3
    UNION ALL
    -- Out-of-range subjects have only their own attempt time.
    SELECT 1 FROM (
        SELECT work_kind, subject_key FROM engine_due_entries d
        WHERE d.work_kind = k.value AND d.entry_role = 'item' AND d.effective_due_ms < -9223372036854
        UNION ALL
        SELECT work_kind, subject_key FROM engine_due_entries d
        WHERE d.work_kind = k.value AND d.entry_role = 'item' AND d.effective_due_ms > 9223372036854
    ) damaged
    LEFT JOIN engine_due_attempt_controls a
        ON a.machine_kind = damaged.work_kind AND a.subject_key = damaged.subject_key
    WHERE k.value IN ('notice_window', 'workspace_drain') AND typeof(damaged.subject_key) = 'text'
        AND COALESCE(a.retired, 0) = 0
        AND COALESCE(a.due_at_ms, 0) BETWEEN ?2 + 1 AND ?3
))
LIMIT 1
