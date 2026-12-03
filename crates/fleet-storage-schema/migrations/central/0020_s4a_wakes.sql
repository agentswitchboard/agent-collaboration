-- wakes/DEL-02 Slice 2e-1: S4a wakes, their deliveries, their change history and
-- the receipt Central keeps for every recorded wake operation.
--
-- One owner table holds every wake. wake_kind tells the five-minute timer wake
-- ('timer', every row written before this migration) from an S4a wake ('s4a').
-- The timer wake's due lane reads only its own kind: an S4a wake is never fired
-- or judged by the timer machine. Every new column is validated in Rust when it
-- is written and read (AGENTS.md); S4a rows keep due_at as their first due time.
ALTER TABLE automation_wakes ADD COLUMN wake_kind TEXT NOT NULL DEFAULT 'timer';
ALTER TABLE automation_wakes ADD COLUMN created_by TEXT;
ALTER TABLE automation_wakes ADD COLUMN delivery_mode TEXT;
ALTER TABLE automation_wakes ADD COLUMN generation_guard TEXT;
ALTER TABLE automation_wakes ADD COLUMN timing_rule TEXT;
ALTER TABLE automation_wakes ADD COLUMN expires_at TEXT;
ALTER TABLE automation_wakes ADD COLUMN next_due_at TEXT;
ALTER TABLE automation_wakes ADD COLUMN first_fire_json TEXT;
ALTER TABLE automation_wakes ADD COLUMN delivery_link_json TEXT;
ALTER TABLE automation_wakes ADD COLUMN finished_reason TEXT;
ALTER TABLE automation_wakes ADD COLUMN latest_change_id TEXT;
-- An S4a wake's identities in one spelling each: the target session's machine and
-- session ids, and its creator's key. The slot, the slot read and a session's
-- visibility are keyed on these, never on how the JSON in target or created_by is
-- spelled; the Rust decoder refuses a row whose JSON disagrees with them.
ALTER TABLE automation_wakes ADD COLUMN target_machine_id TEXT;
ALTER TABLE automation_wakes ADD COLUMN target_session_id TEXT;
ALTER TABLE automation_wakes ADD COLUMN created_by_key TEXT;

-- The timer lane's views are rebuilt on indexes that exclude S4a wakes.
-- Dependent views are dropped before the views they read, then rebuilt.
DROP VIEW engine_due_rows;
DROP VIEW engine_production_due_rows;
DROP VIEW engine_grid_due_rows;
DROP VIEW wake_due_rows;
DROP VIEW wake_due_candidates;
DROP INDEX wakes_due;
DROP INDEX wakes_unknown_state_due;

CREATE INDEX wakes_due ON automation_wakes(due_at) WHERE state = 'active' AND wake_kind <> 's4a';
CREATE INDEX wakes_unknown_state_due ON automation_wakes(due_at) WHERE state NOT IN ('active','done','disabled') AND wake_kind <> 's4a';

CREATE VIEW wake_due_candidates AS
SELECT wake_id,due_at,state FROM automation_wakes INDEXED BY wakes_due WHERE state='active' AND wake_kind <> 's4a'
UNION ALL
SELECT wake_id,due_at,state FROM automation_wakes INDEXED BY wakes_unknown_state_due WHERE state NOT IN ('active','done','disabled') AND wake_kind <> 's4a';

CREATE VIEW wake_due_rows(due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm) AS
WITH source_attempt AS (
  SELECT 1 AS control_present, due_at_ms FROM engine_due_attempt_controls
  WHERE machine_kind='engine_source' AND subject_key='wake_timer'
)
SELECT 'on_grid', 1, s.wake_id, CASE WHEN unixepoch(s.due_at) IS NULL OR abs(unixepoch(s.due_at)*1000+CAST(substr(strftime('%f',s.due_at),4,3) AS INTEGER))>9223372036854 THEN 0 ELSE unixepoch(s.due_at)*1000+CAST(substr(strftime('%f',s.due_at),4,3) AS INTEGER) END,
       CASE WHEN a.uses_subject_attempt = 1 THEN a.due_at_ms WHEN s.state!='active' THEN 0 ELSE CASE WHEN unixepoch(s.due_at) IS NULL OR abs(unixepoch(s.due_at)*1000+CAST(substr(strftime('%f',s.due_at),4,3) AS INTEGER))>9223372036854 THEN 0 ELSE unixepoch(s.due_at)*1000+CAST(substr(strftime('%f',s.due_at),4,3) AS INTEGER) END END, source_attempt.control_present IS NULL
FROM wake_due_candidates s
LEFT JOIN engine_due_attempt_controls a
  ON a.machine_kind='wake_timer' AND a.subject_key=s.wake_id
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

-- S4a wakes are listed in ascending UUIDv7 order, and a target session holds at
-- most one active or paused S4a wake (R4): a second can never be written.
CREATE INDEX s4a_wakes_by_id ON automation_wakes(wake_id) WHERE wake_kind = 's4a';
CREATE UNIQUE INDEX s4a_wake_slot ON automation_wakes(target_machine_id, target_session_id) WHERE wake_kind = 's4a' AND state IN ('active','paused');

-- One delivery of an S4a wake's message. state names the delivery machine's
-- state; state_json holds its whole detail and handoff_json the saved message.
CREATE TABLE automation_wake_deliveries (
    delivery_id TEXT PRIMARY KEY NOT NULL,
    wake_id TEXT NOT NULL REFERENCES automation_wakes(wake_id),
    occurrence_id TEXT NOT NULL,
    mail_message_id TEXT NOT NULL,
    covered_through_at TEXT NOT NULL,
    state TEXT NOT NULL,
    attempt_count INTEGER NOT NULL,
    next_retry_at TEXT,
    state_json TEXT NOT NULL,
    handoff_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX wake_deliveries_by_wake ON automation_wake_deliveries(wake_id, delivery_id);
CREATE INDEX wake_deliveries_retry_due ON automation_wake_deliveries(next_retry_at) WHERE state = 'retryable';

-- Every change to an automation, in UUIDv7 order: the change ids the wire's
-- expectedChangeId names.
CREATE TABLE automation_events (
    event_id TEXT PRIMARY KEY NOT NULL,
    automation_kind TEXT NOT NULL,
    automation_id TEXT NOT NULL,
    event_kind TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX automation_events_by_subject ON automation_events(automation_kind, automation_id, event_id);

-- The answer Central recorded for one write, keyed by the caller's operation
-- id: a repeat from the same caller with the same request gets it back.
CREATE TABLE automation_operation_receipts (
    operation_id TEXT PRIMARY KEY NOT NULL,
    caller_scope TEXT NOT NULL,
    operation_kind TEXT NOT NULL,
    request_fingerprint TEXT NOT NULL,
    reply_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
