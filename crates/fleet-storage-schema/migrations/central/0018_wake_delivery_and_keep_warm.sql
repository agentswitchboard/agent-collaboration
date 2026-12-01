-- wakes/DEL-02: wake delivery to the Mac and Central-owned keep-warm policy.

-- A fired wake is a Central system message like a notice: it is offered to the
-- target Mac for 24 hours and then expires. The expiry view and its seek index
-- gain the 'wake' kind; everything else in them is unchanged.
DROP INDEX messages_system_expiry_due;
CREATE INDEX messages_system_expiry_due ON mail_messages(delivery_window_ends_at) WHERE state='queued' AND message_kind IN ('notice','deliveryOutcome','wake') AND delivery_window_ends_at IS NOT NULL;

DROP VIEW system_message_expiry_due_rows;
CREATE VIEW system_message_expiry_due_rows(due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm) AS
WITH source_attempt AS (
  SELECT 1 AS control_present, due_at_ms FROM engine_due_attempt_controls
  WHERE machine_kind='engine_source' AND subject_key='system_message_expiry'
)
SELECT 'on_grid', 1, s.message_id, CASE WHEN unixepoch(s.delivery_window_ends_at) IS NULL OR abs(unixepoch(s.delivery_window_ends_at)*1000+CAST(substr(strftime('%f',s.delivery_window_ends_at),4,3) AS INTEGER))>9223372036854 THEN 0 ELSE unixepoch(s.delivery_window_ends_at)*1000+CAST(substr(strftime('%f',s.delivery_window_ends_at),4,3) AS INTEGER) END,
       CASE WHEN a.uses_subject_attempt = 1 THEN a.due_at_ms WHEN s.state!='queued' THEN 0 ELSE CASE WHEN unixepoch(s.delivery_window_ends_at) IS NULL OR abs(unixepoch(s.delivery_window_ends_at)*1000+CAST(substr(strftime('%f',s.delivery_window_ends_at),4,3) AS INTEGER))>9223372036854 THEN 0 ELSE unixepoch(s.delivery_window_ends_at)*1000+CAST(substr(strftime('%f',s.delivery_window_ends_at),4,3) AS INTEGER) END END, source_attempt.control_present IS NULL
FROM mail_messages s
LEFT JOIN engine_due_attempt_controls a
  ON a.machine_kind='system_message_expiry' AND a.subject_key=s.message_id
LEFT JOIN source_attempt ON 1
WHERE s.state='queued' AND s.message_kind IN ('notice','deliveryOutcome','wake') AND s.delivery_window_ends_at IS NOT NULL AND COALESCE(a.retired,0)=0
UNION ALL
SELECT 'on_grid', 0, NULL, NULL, due_at_ms, 1 FROM source_attempt;

-- Prompt-cache keep-warm overrides (initiative/D99). Central compiles each
-- harness's default policy; a row here replaces it for the organization, one
-- workspace, one machine or one session, and the narrowest row wins. Rows are
-- sparse: no row means the default. scope_kind, scope_id and harness_kind are
-- validated by Rust enums and typed ids, and every_minutes and for_hours are
-- set exactly when enabled is 1, inside the bounds Rust enforces (AGENTS.md).
CREATE TABLE keep_warm_overrides (
    override_id TEXT PRIMARY KEY NOT NULL,
    scope_kind TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    harness_kind TEXT NOT NULL,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    every_minutes INTEGER,
    for_hours INTEGER,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (scope_kind, scope_id, harness_kind)
);
