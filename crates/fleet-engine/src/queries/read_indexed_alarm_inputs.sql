WITH workspace_drain_minimum(due_at_ms) AS (
    -- A source-control row copies its source's attempt record. It counts only while
    -- that record exists: a row left behind once the record is gone is ignored, so the
    -- source's own due times drive the alarm again and an idle organization asks for
    -- none. A retired record projects no time and holds its source. A live record's
    -- projected time no alarm can carry, or a projected time that is missing, falls
    -- back to the record's own next try, and then to now: a live record always wakes.
    SELECT CASE WHEN EXISTS (
        SELECT 1 FROM engine_due_entries d
        JOIN engine_due_attempt_controls a
            ON a.machine_kind = 'legacy_workspace_drains' AND a.subject_key = 'all'
        WHERE d.work_kind = 'legacy_workspace_drains'
            AND d.entry_role = 'source_control' AND d.subject_key = d.work_kind
    ) THEN (
        SELECT CASE
            WHEN COALESCE(a.retired, 0) = 1 THEN NULL
            WHEN typeof(d.effective_due_ms) = 'integer'
                AND d.effective_due_ms BETWEEN -9223372036854 AND 9223372036854
                THEN d.effective_due_ms
            WHEN typeof(a.due_at_ms) = 'integer'
                AND a.due_at_ms BETWEEN -9223372036854 AND 9223372036854
                THEN a.due_at_ms
            ELSE 0
        END FROM engine_due_entries d
        JOIN engine_due_attempt_controls a
            ON a.machine_kind = 'legacy_workspace_drains' AND a.subject_key = 'all'
        WHERE d.work_kind = 'legacy_workspace_drains'
            AND d.entry_role = 'source_control' AND d.subject_key = d.work_kind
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
-- Per kind, the earliest item due time an alarm can be published for. Notice windows,
-- whose items each run under their own attempt record, wake Central for every item
-- the due reads take, split into three seeks on engine_due_entries_seek that together
-- cover every stored time: inside the publishable range, where a fractional time
-- (only damage leaves one) wakes at the next whole millisecond, the first one at which
-- the bounded due read takes it; below the range, which that read takes at once; and
-- above it, or not a number, which the notice fallback read takes. Out of range, an
-- item is due at its own attempt's next try, or now when it has none, and a retired
-- one never wakes Central. A retired notice window never wakes Central inside the range
-- either, and a fractional one whose attempt is waiting for its next try is left to
-- that try (the fourth candidate), so neither stands in the seek for an earlier healthy
-- window. None of the four can be an unpublishable time, so one damaged item never stops
-- the alarm for the others; every other kind keeps waking on its readable items only.
-- Items whose subject is not text never wake Central.
grid_candidates(work_kind, readable_due, below_range_due, above_range_due, attempt_due) AS (
    SELECT k.work_kind, (
        SELECT CASE
            WHEN typeof(d.effective_due_ms) = 'integer' THEN d.effective_due_ms
            ELSE CAST(d.effective_due_ms AS INTEGER)
                + CASE WHEN d.effective_due_ms > CAST(d.effective_due_ms AS INTEGER)
                    THEN 1 ELSE 0 END
        END FROM engine_due_entries d
        LEFT JOIN engine_due_attempt_controls a
            ON k.work_kind = 'notice_window'
            AND a.machine_kind = d.work_kind AND a.subject_key = d.subject_key
        WHERE d.work_kind = k.work_kind AND d.entry_role = 'item'
            AND d.effective_due_ms BETWEEN -9223372036854 AND 9223372036854
            AND (typeof(d.effective_due_ms) = 'integer'
                OR (k.work_kind = 'notice_window' AND typeof(d.effective_due_ms) = 'real'))
            AND typeof(d.subject_key) = 'text'
            AND (k.work_kind <> 'notice_window'
                OR (COALESCE(a.retired, 0) = 0
                    AND (typeof(d.effective_due_ms) = 'integer'
                        OR COALESCE(a.uses_subject_attempt, 0) = 0)))
        ORDER BY d.effective_due_ms, d.subject_key LIMIT 1
    ), (
        SELECT MIN(CASE WHEN a.uses_subject_attempt = 1
                AND typeof(a.due_at_ms) = 'integer'
                AND a.due_at_ms BETWEEN -9223372036854 AND 9223372036854
            THEN a.due_at_ms ELSE 0 END)
        FROM engine_due_entries d
        LEFT JOIN engine_due_attempt_controls a
            ON a.machine_kind = d.work_kind AND a.subject_key = d.subject_key
        WHERE k.work_kind = 'notice_window'
            AND d.work_kind = k.work_kind AND d.entry_role = 'item'
            AND d.effective_due_ms < -9223372036854
            AND typeof(d.subject_key) = 'text'
            AND COALESCE(a.retired, 0) = 0
    ), (
        SELECT MIN(CASE WHEN a.uses_subject_attempt = 1
                AND typeof(a.due_at_ms) = 'integer'
                AND a.due_at_ms BETWEEN -9223372036854 AND 9223372036854
            THEN a.due_at_ms ELSE 0 END)
        FROM engine_due_entries d
        LEFT JOIN engine_due_attempt_controls a
            ON a.machine_kind = d.work_kind AND a.subject_key = d.subject_key
        WHERE k.work_kind = 'notice_window'
            AND d.work_kind = k.work_kind AND d.entry_role = 'item'
            AND d.effective_due_ms > 9223372036854
            AND typeof(d.subject_key) = 'text'
            AND COALESCE(a.retired, 0) = 0
    ), (
        -- Exactly the windows the first seek leaves to their attempt: a fractional time
        -- inside the range whose live attempt waits for its next try. Each wakes Central at
        -- that try, or, when its stored time is later, at the first whole millisecond the
        -- due read takes it, never before a read can find it. An attempt whose window has no
        -- due entry never wakes Central. The attempts drive the read (CROSS JOIN keeps that
        -- order) and each window is found by its key (INDEXED BY keeps the range on the due
        -- time off the probe), so the healthy backlog is never walked.
        SELECT MIN(MAX(
            CASE WHEN typeof(a.due_at_ms) = 'integer'
                    AND a.due_at_ms BETWEEN -9223372036854 AND 9223372036854
                THEN a.due_at_ms ELSE 0 END,
            CAST(d.effective_due_ms AS INTEGER)
                + CASE WHEN d.effective_due_ms > CAST(d.effective_due_ms AS INTEGER)
                    THEN 1 ELSE 0 END
        ))
        FROM engine_due_attempt_controls a
        CROSS JOIN engine_due_entries d INDEXED BY engine_due_entries_kind_role_subject
            ON d.work_kind = a.machine_kind AND d.entry_role = 'item'
            AND d.subject_key = a.subject_key
        WHERE k.work_kind = 'notice_window'
            AND a.machine_kind = 'notice_window'
            AND COALESCE(a.retired, 0) = 0
            AND a.uses_subject_attempt = 1
            AND typeof(d.effective_due_ms) = 'real'
            AND d.effective_due_ms BETWEEN -9223372036854 AND 9223372036854
            AND typeof(d.subject_key) = 'text'
    )
    FROM grid_kinds k
),
grid_minima(due_at_ms) AS (
    SELECT CASE WHEN EXISTS (
        SELECT 1 FROM engine_due_entries d
        JOIN engine_due_attempt_controls a
            ON a.machine_kind = 'engine_source' AND a.subject_key = d.work_kind
        WHERE d.work_kind = c.work_kind
            AND d.entry_role = 'source_control' AND d.subject_key = c.work_kind
    ) THEN (
        -- A live source's time no alarm can carry, or a missing one, never wins the
        -- minimum as an unpublishable time and never hides the source's next try.
        SELECT CASE
            WHEN COALESCE(a.retired, 0) = 1 THEN NULL
            WHEN typeof(d.effective_due_ms) = 'integer'
                AND d.effective_due_ms BETWEEN -9223372036854 AND 9223372036854
                THEN d.effective_due_ms
            WHEN typeof(a.due_at_ms) = 'integer'
                AND a.due_at_ms BETWEEN -9223372036854 AND 9223372036854
                THEN a.due_at_ms
            ELSE 0
        END FROM engine_due_entries d
        JOIN engine_due_attempt_controls a
            ON a.machine_kind = 'engine_source' AND a.subject_key = d.work_kind
        WHERE d.work_kind = c.work_kind
            AND d.entry_role = 'source_control' AND d.subject_key = c.work_kind
    -- Each argument leads with a different candidate, so the least of the four is
    -- the least candidate present, and NULL only when none is.
    ) ELSE MIN(
        COALESCE(c.readable_due, c.below_range_due, c.above_range_due, c.attempt_due),
        COALESCE(c.below_range_due, c.above_range_due, c.attempt_due, c.readable_due),
        COALESCE(c.above_range_due, c.attempt_due, c.readable_due, c.below_range_due),
        COALESCE(c.attempt_due, c.readable_due, c.below_range_due, c.above_range_due)
    ) END
    FROM grid_candidates c
)
SELECT
    (SELECT MIN(due_at_ms) FROM grid_minima) AS "on_grid_due?: i64",
    (SELECT due_at_ms FROM workspace_drain_minimum) AS "workspace_drain_due?: i64"
WHERE EXISTS (SELECT 1 FROM signin_provisioned_for_engine)
