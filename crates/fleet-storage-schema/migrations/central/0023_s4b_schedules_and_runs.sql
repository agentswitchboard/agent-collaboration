-- S4b schedules share their owner table with timer schedules. The timer due
-- views keep their column contracts and consider only timer rows.
ALTER TABLE automation_schedules ADD COLUMN schedule_kind TEXT NOT NULL DEFAULT 'timer';
ALTER TABLE automation_schedules ADD COLUMN target_machine_id TEXT;
ALTER TABLE automation_schedules ADD COLUMN target_session_id TEXT;
ALTER TABLE automation_schedules ADD COLUMN ownership TEXT;
ALTER TABLE automation_schedules ADD COLUMN run_timeout_seconds INTEGER;
ALTER TABLE automation_schedules ADD COLUMN created_by_json TEXT;
ALTER TABLE automation_schedules ADD COLUMN created_by_key TEXT;
ALTER TABLE automation_schedules ADD COLUMN ends_at_json TEXT;

DROP VIEW engine_due_rows;
DROP VIEW engine_production_due_rows;
DROP VIEW engine_grid_due_rows;
DROP VIEW schedule_due_rows;
DROP VIEW schedule_due_candidates;
DROP INDEX automations_due;
DROP INDEX automations_unknown_state_due;

CREATE INDEX automations_due ON automation_schedules(next_due_at)
    WHERE state = 'active' AND next_due_at IS NOT NULL AND schedule_kind <> 's4b';

CREATE INDEX automations_unknown_state_due ON automation_schedules(next_due_at) WHERE (state NOT IN ('active','done','disabled') OR (state='active' AND next_due_at IS NULL)) AND schedule_kind <> 's4b';
CREATE VIEW schedule_due_candidates AS
SELECT automation_id,next_due_at,state FROM automation_schedules INDEXED BY automations_due WHERE state='active' AND next_due_at IS NOT NULL AND schedule_kind <> 's4b'
UNION ALL
SELECT automation_id,next_due_at,state FROM automation_schedules INDEXED BY automations_unknown_state_due WHERE (state NOT IN ('active','done','disabled') OR (state='active' AND next_due_at IS NULL)) AND schedule_kind <> 's4b';

CREATE VIEW schedule_due_rows(due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm) AS
WITH source_attempt AS (
  SELECT 1 AS control_present, due_at_ms FROM engine_due_attempt_controls
  WHERE machine_kind='engine_source' AND subject_key='automation_timer'
)
SELECT 'on_grid', 1, s.automation_id, CASE WHEN unixepoch(s.next_due_at) IS NULL OR abs(unixepoch(s.next_due_at)*1000+CAST(substr(strftime('%f',s.next_due_at),4,3) AS INTEGER))>9223372036854 THEN 0 ELSE unixepoch(s.next_due_at)*1000+CAST(substr(strftime('%f',s.next_due_at),4,3) AS INTEGER) END,
       CASE WHEN a.uses_subject_attempt = 1 THEN a.due_at_ms WHEN s.state!='active' THEN 0 ELSE CASE WHEN unixepoch(s.next_due_at) IS NULL OR abs(unixepoch(s.next_due_at)*1000+CAST(substr(strftime('%f',s.next_due_at),4,3) AS INTEGER))>9223372036854 THEN 0 ELSE unixepoch(s.next_due_at)*1000+CAST(substr(strftime('%f',s.next_due_at),4,3) AS INTEGER) END END, source_attempt.control_present IS NULL
FROM schedule_due_candidates s
LEFT JOIN engine_due_attempt_controls a
  ON a.machine_kind='automation_timer' AND a.subject_key=s.automation_id
LEFT JOIN source_attempt ON 1
WHERE COALESCE(a.retired,0)=0
UNION ALL
SELECT 'on_grid', 0, NULL, NULL, due_at_ms, 1 FROM source_attempt;

CREATE VIEW engine_grid_due_rows(due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm) AS
SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM wake_due_rows
UNION ALL SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM schedule_due_rows
UNION ALL SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM direct_message_due_rows
UNION ALL SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM system_message_expiry_due_rows
UNION ALL SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM notice_window_due_rows;

CREATE VIEW engine_production_due_rows(due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm) AS
SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM engine_grid_due_rows
UNION ALL SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM engine_legacy_due_rows;

CREATE VIEW engine_due_rows(due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm) AS
SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM engine_production_due_rows;

CREATE INDEX s4b_schedules_by_id ON automation_schedules(automation_id) WHERE schedule_kind = 's4b';
CREATE INDEX s4b_schedules_by_target ON automation_schedules(target_machine_id, target_session_id)
    WHERE schedule_kind = 's4b';
-- A schedule keeps its own thread until the finished schedule is pruned.
CREATE UNIQUE INDEX s4b_schedule_own_thread ON automation_schedules(target_machine_id, target_session_id)
    WHERE schedule_kind = 's4b' AND ownership = 'ownThread';

CREATE TABLE automation_schedule_runs (
    run_id TEXT PRIMARY KEY NOT NULL,
    schedule_id TEXT NOT NULL REFERENCES automation_schedules(automation_id),
    instruction_text TEXT NOT NULL,
    target_machine_id TEXT NOT NULL,
    target_session_id TEXT NOT NULL,
    effective_timeout_seconds INTEGER NOT NULL,
    due_at TEXT NOT NULL,
    retry_count INTEGER NOT NULL,
    state TEXT NOT NULL,
    state_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX s4b_runs_by_schedule ON automation_schedule_runs(schedule_id, run_id);
CREATE INDEX s4b_runs_by_state ON automation_schedule_runs(state, run_id);

-- The independent owner reference for comparing S4b's indexed due projection.
-- Extract the whole seconds separately because SQLite rounds fractional seconds.
CREATE VIEW s4b_owner_due_times(work_kind, subject_key, occurrence_ms) AS
WITH run_times AS (
    SELECT run_id, state, due_at, updated_at, CASE state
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
    SELECT run_id, state, due_at,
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
        WHEN 'starting' THEN min(base_ms + 60000, unixepoch(due_at) * 1000 + 950001)
        WHEN 'finished' THEN base_ms + 5184000000
        WHEN 'failed' THEN base_ms + 5184000000
        WHEN 'timed_out' THEN base_ms + 5184000000
        WHEN 'missed' THEN base_ms + 5184000000
        ELSE base_ms END
    FROM run_millis
)
SELECT work_kind, subject_key, occurrence_ms
FROM owners WHERE occurrence_ms BETWEEN -9223372036854 AND 9223372036854;
