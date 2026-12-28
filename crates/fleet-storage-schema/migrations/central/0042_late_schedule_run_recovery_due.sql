-- A run's fifteen minutes of tries count from the later of its own mark and the last five-minute
-- mark before it was recorded (ScheduleRunRecord::first_try_mark). Until now this view counted a
-- starting run's last recovery from its own mark only, so the store and the run disagreed about a
-- run recorded late, after downtime.
DROP VIEW s4b_owner_due_times;
CREATE VIEW s4b_owner_due_times(work_kind, subject_key, occurrence_ms) AS
WITH run_times AS (
    SELECT run_id, state, due_at, created_at, updated_at, CASE state
        WHEN 'due' THEN due_at
        WHEN 'retrying' THEN json_extract(state_json, '$.nextRetryAt')
        WHEN 'running' THEN json_extract(state_json, '$.timeoutAt')
        WHEN 'starting' THEN updated_at
        WHEN 'finished' THEN json_extract(state_json, '$.finishedAt')
        WHEN 'failed' THEN json_extract(state_json, '$.finishedAt')
        WHEN 'timed_out' THEN json_extract(state_json, '$.timedOutAt')
        WHEN 'missed' THEN json_extract(state_json, '$.missedAt')
    END AS run_time
    FROM automation_schedule_runs
),
run_millis AS (
    SELECT run_id, state,
        max(unixepoch(due_at), unixepoch(substr(created_at, 1, 19) || 'Z') / 300 * 300) AS first_try_mark,
        unixepoch(substr(run_time, 1, 19) || 'Z') * 1000
        + CASE WHEN substr(run_time, 20, 1) = '.'
            THEN CAST(substr(substr(run_time, 21, length(run_time) - 21) || '000', 1, 3) AS INTEGER)
                + (trim(substr(run_time, 24, max(length(run_time) - 24, 0)), '0') <> '')
            ELSE 0 END AS base_ms
    FROM run_times
),
owners AS (
    SELECT 's4b_schedule' AS work_kind, automation_id AS subject_key,
        unixepoch(substr(CASE state WHEN 'active' THEN next_due_at ELSE updated_at END, 1, 19) || 'Z') * 1000
        + CASE state WHEN 'finished' THEN 5184000000 + CAST(substr(updated_at, 21, 3) AS INTEGER)
                     ELSE 0 END AS occurrence_ms
    FROM automation_schedules s
    WHERE schedule_kind = 's4b'
        AND (state = 'active' OR (state = 'finished' AND NOT EXISTS (
            SELECT 1 FROM automation_schedule_runs r WHERE r.schedule_id = s.automation_id
        )))
    UNION ALL
    SELECT 's4b_schedule_run', run_id, CASE state
        WHEN 'starting' THEN min(base_ms + 60000, first_try_mark * 1000 + 950001)
        WHEN 'finished' THEN base_ms + 5184000000
        WHEN 'failed' THEN base_ms + 5184000000
        WHEN 'timed_out' THEN base_ms + 5184000000
        WHEN 'missed' THEN base_ms + 5184000000
        ELSE base_ms END
    FROM run_millis
)
SELECT work_kind, subject_key, occurrence_ms
FROM owners WHERE occurrence_ms BETWEEN -9223372036854 AND 9223372036854;

-- A late run that is starting right now keeps its published due time in step with the view, or
-- the engine would find it due at a time the run no longer has and never move it. A run whose
-- failed work waits for its own next try keeps that time.
UPDATE engine_due_entries
SET occurrence_ms = owner.occurrence_ms,
    effective_due_ms = CASE WHEN effective_due_ms = base_due_ms THEN owner.occurrence_ms
                            ELSE effective_due_ms END,
    base_due_ms = owner.occurrence_ms
FROM s4b_owner_due_times AS owner
WHERE engine_due_entries.work_kind = 's4b_schedule_run'
    AND engine_due_entries.entry_role = 'item'
    AND engine_due_entries.subject_key IN
        (SELECT run_id FROM automation_schedule_runs WHERE state = 'starting')
    AND owner.work_kind = 's4b_schedule_run'
    AND owner.subject_key = engine_due_entries.subject_key
    AND owner.occurrence_ms <> engine_due_entries.occurrence_ms;
