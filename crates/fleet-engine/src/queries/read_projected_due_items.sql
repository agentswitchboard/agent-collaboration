-- A kind's due items in dispatch order. An item whose stored due time is not an
-- integer an alarm can be published for is due when its own attempt says (its next
-- try), or now when it has none, so it is read and charged to its own record; a
-- retired one is never read. Items whose subject is not text come after every
-- readable one, so they never take a readable item's place under the cap.
WITH candidates AS (
    SELECT
        d.subject_key,
        d.occurrence_ms,
        d.effective_due_ms,
        CASE
            WHEN typeof(d.effective_due_ms) = 'integer'
                AND d.effective_due_ms BETWEEN -9223372036854 AND 9223372036854
                THEN d.effective_due_ms
            WHEN COALESCE(a.retired, 0) = 1 THEN NULL
            WHEN a.uses_subject_attempt = 1 THEN a.due_at_ms
            ELSE 0
        END AS due_order
    FROM engine_due_entries d
    LEFT JOIN engine_due_attempt_controls a
        ON a.machine_kind = d.work_kind AND a.subject_key = d.subject_key
    WHERE d.work_kind = ?1 AND d.entry_role = 'item'
        AND d.effective_due_ms IS NOT NULL
)
SELECT
    subject_key AS "subject_key?: String",
    occurrence_ms AS "occurrence_ms!: i64",
    effective_due_ms AS "effective_due_ms!: i64"
FROM candidates
WHERE due_order <= ?2
ORDER BY typeof(subject_key) <> 'text', due_order, subject_key
LIMIT ?3
