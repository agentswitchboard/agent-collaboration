SELECT occurrence_ms AS "occurrence_ms?: i64"
FROM engine_due_entries
WHERE work_kind = ?1 AND entry_role = 'item' AND subject_key = ?2
    AND typeof(occurrence_ms) = 'integer'
