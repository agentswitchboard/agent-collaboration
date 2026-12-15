-- Each armed cursor contributes through its own workspace attempt.
DROP VIEW engine_due_rows;
DROP VIEW engine_production_due_rows;
DROP VIEW engine_legacy_due_rows;
DROP VIEW engine_grid_due_rows;
DROP VIEW workspace_drain_due_rows;

CREATE VIEW workspace_drain_due_rows(due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm) AS
WITH source_attempt AS (
  SELECT 1 AS control_present, due_at_ms FROM engine_due_attempt_controls
  WHERE machine_kind='engine_source' AND subject_key='workspace_drain'
)
SELECT 'on_grid', 1, s.workspace_id,
       CASE WHEN unixepoch(s.drain_due_at) IS NULL OR abs(unixepoch(s.drain_due_at)*1000+CAST(substr(strftime('%f',s.drain_due_at),4,3) AS INTEGER))>9223372036854 THEN 0 ELSE unixepoch(s.drain_due_at)*1000+CAST(substr(strftime('%f',s.drain_due_at),4,3) AS INTEGER) END,
       CASE WHEN a.uses_subject_attempt = 1 THEN a.due_at_ms ELSE CASE WHEN unixepoch(s.drain_due_at) IS NULL OR abs(unixepoch(s.drain_due_at)*1000+CAST(substr(strftime('%f',s.drain_due_at),4,3) AS INTEGER))>9223372036854 THEN 0 ELSE unixepoch(s.drain_due_at)*1000+CAST(substr(strftime('%f',s.drain_due_at),4,3) AS INTEGER) END END,
       source_attempt.control_present IS NULL
FROM mail_workspace_drains s
LEFT JOIN engine_due_attempt_controls a
  ON a.machine_kind='workspace_drain' AND a.subject_key=s.workspace_id
LEFT JOIN source_attempt ON 1
WHERE s.drain_due_at IS NOT NULL AND COALESCE(a.retired,0)=0
UNION ALL
SELECT 'on_grid', 0, NULL, NULL, due_at_ms, 1 FROM source_attempt;

CREATE VIEW engine_grid_due_rows(due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm) AS
-- Workerd allows five terms per compound SELECT. Group the four timer sources.
WITH timers AS (
  SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM wake_due_rows
  UNION ALL SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM schedule_due_rows
  UNION ALL SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM direct_message_due_rows
  UNION ALL SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM system_message_expiry_due_rows
)
SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM timers
UNION ALL SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM notice_window_due_rows
UNION ALL SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM workspace_drain_due_rows;

CREATE VIEW engine_production_due_rows(due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm) AS
SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM engine_grid_due_rows;

CREATE VIEW engine_due_rows(due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm) AS
SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM engine_production_due_rows;
