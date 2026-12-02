-- Notice windows whose stored due time no alarm can carry (past the publishable range,
-- or not an integer at all) and that the bounded due seek therefore never returns: it
-- reads every time at or before the horizon, so this reads only those after it, and
-- no row is read twice. Each runs under its own attempt record, so it is due when that
-- attempt says (its next try), or now when it has none; a retired one is never read.
-- Read only for notice windows, after every readable one, to fill what the seek left
-- of the cap.
SELECT
    d.subject_key AS "subject_key?: String",
    d.occurrence_ms AS "occurrence_ms!: i64",
    d.effective_due_ms AS "effective_due_ms!: i64"
FROM engine_due_entries d
LEFT JOIN engine_due_attempt_controls a
    ON a.machine_kind = d.work_kind AND a.subject_key = d.subject_key
WHERE d.work_kind = 'notice_window' AND d.entry_role = 'item'
    AND d.effective_due_ms IS NOT NULL AND d.effective_due_ms > ?1
    AND typeof(d.subject_key) = 'text'
    AND (typeof(d.effective_due_ms) <> 'integer' OR d.effective_due_ms > 9223372036854)
    AND COALESCE(a.retired, 0) = 0
    AND CASE WHEN a.uses_subject_attempt = 1 THEN a.due_at_ms ELSE 0 END <= ?1
ORDER BY CASE WHEN a.uses_subject_attempt = 1 THEN a.due_at_ms ELSE 0 END, d.subject_key
LIMIT ?2
