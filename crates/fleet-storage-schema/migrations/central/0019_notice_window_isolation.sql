-- Notice windows are per-window on-grid subjects (O2): one corrupt window
-- records its own attempt and never holds another recipient's notices.
-- Dependent lane views are dropped before the view they read, then rebuilt.
DROP VIEW engine_due_rows;
DROP VIEW engine_production_due_rows;
DROP VIEW engine_legacy_due_rows;
DROP VIEW engine_grid_due_rows;
DROP VIEW notice_window_due_rows;

CREATE VIEW notice_window_due_rows(due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm) AS
WITH source_attempt AS (
  SELECT 1 AS control_present, due_at_ms FROM engine_due_attempt_controls
  WHERE machine_kind='engine_source' AND subject_key='notice_window'
)
SELECT 'on_grid', 1, s.window_id, CASE WHEN unixepoch(s.due_at) IS NULL OR abs(unixepoch(s.due_at)*1000+CAST(substr(strftime('%f',s.due_at),4,3) AS INTEGER))>9223372036854 THEN 0 ELSE unixepoch(s.due_at)*1000+CAST(substr(strftime('%f',s.due_at),4,3) AS INTEGER) END,
       CASE WHEN a.uses_subject_attempt = 1 THEN a.due_at_ms ELSE CASE WHEN unixepoch(s.due_at) IS NULL OR abs(unixepoch(s.due_at)*1000+CAST(substr(strftime('%f',s.due_at),4,3) AS INTEGER))>9223372036854 THEN 0 ELSE unixepoch(s.due_at)*1000+CAST(substr(strftime('%f',s.due_at),4,3) AS INTEGER) END END, source_attempt.control_present IS NULL
FROM mail_notification_windows s
LEFT JOIN engine_due_attempt_controls a
  ON a.machine_kind='notice_window' AND a.subject_key=s.window_id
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

CREATE VIEW engine_legacy_due_rows(due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm) AS
SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM workspace_drain_due_rows;

CREATE VIEW engine_production_due_rows(due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm) AS
SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM engine_grid_due_rows
UNION ALL SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM engine_legacy_due_rows;

CREATE VIEW engine_due_rows(due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm) AS
SELECT due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm FROM engine_production_due_rows;
