WITH workspace_drain_minimum(due_at_ms) AS (
    SELECT CASE WHEN EXISTS (
        SELECT 1 FROM engine_due_entries
        WHERE work_kind = 'legacy_workspace_drains'
            AND entry_role = 'source_control' AND subject_key = work_kind
    ) THEN (
        -- A source time no alarm can carry wakes Central now; none is ever returned.
        SELECT CASE
            WHEN effective_due_ms IS NULL THEN NULL
            WHEN typeof(effective_due_ms) = 'integer'
                AND effective_due_ms BETWEEN -9223372036854 AND 9223372036854
                THEN effective_due_ms
            ELSE 0
        END FROM engine_due_entries
        WHERE work_kind = 'legacy_workspace_drains'
            AND entry_role = 'source_control' AND subject_key = work_kind
    ) ELSE (
        SELECT CASE WHEN unixepoch(drain_due_at) IS NULL
             OR abs(unixepoch(drain_due_at)*1000+CAST(substr(strftime('%f',drain_due_at),4,3) AS INTEGER)) > 9223372036854
             THEN 0 ELSE unixepoch(drain_due_at)*1000+CAST(substr(strftime('%f',drain_due_at),4,3) AS INTEGER) END
        FROM mail_workspace_drains INDEXED BY workspace_drains_due
        WHERE drain_due_at IS NOT NULL ORDER BY drain_due_at LIMIT 1
    ) END
),
grid_kinds(work_kind) AS (
    SELECT value FROM json_each(?1)
),
-- Per kind, the earliest item due time an alarm can be published for. For notice
-- windows alone, whose items each run under their own attempt record, also the
-- earliest due time of an item whose stored time is not one (its own attempt's next
-- try, or now when it has none; a retired one never wakes Central). Neither can be
-- an unpublishable time, so one damaged item never stops the alarm for the others;
-- every other kind keeps waking on its readable items only. Items whose subject is
-- not text never wake Central.
grid_candidates(work_kind, readable_due, unreadable_due) AS (
    SELECT k.work_kind, (
        SELECT d.effective_due_ms FROM engine_due_entries d
        WHERE d.work_kind = k.work_kind AND d.entry_role = 'item'
            AND d.effective_due_ms BETWEEN -9223372036854 AND 9223372036854
            AND typeof(d.effective_due_ms) = 'integer'
            AND typeof(d.subject_key) = 'text'
        ORDER BY d.effective_due_ms, d.subject_key LIMIT 1
    ), (
        SELECT MIN(CASE WHEN a.uses_subject_attempt = 1 THEN a.due_at_ms ELSE 0 END)
        FROM engine_due_entries d
        LEFT JOIN engine_due_attempt_controls a
            ON a.machine_kind = d.work_kind AND a.subject_key = d.subject_key
        WHERE k.work_kind = 'notice_window'
            AND d.work_kind = k.work_kind AND d.entry_role = 'item'
            AND d.effective_due_ms IS NOT NULL
            AND typeof(d.subject_key) = 'text'
            AND NOT (typeof(d.effective_due_ms) = 'integer'
                AND d.effective_due_ms BETWEEN -9223372036854 AND 9223372036854)
            AND COALESCE(a.retired, 0) = 0
    )
    FROM grid_kinds k
),
grid_minima(due_at_ms) AS (
    SELECT CASE WHEN EXISTS (
        SELECT 1 FROM engine_due_entries d
        WHERE d.work_kind = c.work_kind
            AND d.entry_role = 'source_control' AND d.subject_key = c.work_kind
    ) THEN (
        -- A source time no alarm can carry wakes Central now, so it can never win the
        -- minimum as an unpublishable time and hold every other kind's alarm.
        SELECT CASE
            WHEN d.effective_due_ms IS NULL THEN NULL
            WHEN typeof(d.effective_due_ms) = 'integer'
                AND d.effective_due_ms BETWEEN -9223372036854 AND 9223372036854
                THEN d.effective_due_ms
            ELSE 0
        END FROM engine_due_entries d
        WHERE d.work_kind = c.work_kind
            AND d.entry_role = 'source_control' AND d.subject_key = c.work_kind
    ) ELSE MIN(
        COALESCE(c.readable_due, c.unreadable_due),
        COALESCE(c.unreadable_due, c.readable_due)
    ) END
    FROM grid_candidates c
)
SELECT
    (SELECT MIN(due_at_ms) FROM grid_minima) AS "on_grid_due?: i64",
    (SELECT due_at_ms FROM workspace_drain_minimum) AS "workspace_drain_due?: i64"
WHERE EXISTS (SELECT 1 FROM signin_provisioned_for_engine)
