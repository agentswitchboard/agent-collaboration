-- A kind's due items in dispatch order: one bounded seek on engine_due_entries_seek,
-- both due-time bounds on the index and no sort. A future item, however its time is
-- damaged, is never read before it is due, so it can never hold another item of its
-- kind. An item whose subject is not text is never read at all: it can take no
-- place under the cap and leaves nothing behind that wakes Central early.
SELECT
    subject_key AS "subject_key?: String",
    occurrence_ms AS "occurrence_ms!: i64",
    effective_due_ms AS "effective_due_ms!: i64"
FROM engine_due_entries
WHERE work_kind = ?1 AND entry_role = 'item'
    AND effective_due_ms IS NOT NULL AND effective_due_ms <= ?2
    AND typeof(subject_key) = 'text'
ORDER BY effective_due_ms, subject_key
LIMIT ?3
