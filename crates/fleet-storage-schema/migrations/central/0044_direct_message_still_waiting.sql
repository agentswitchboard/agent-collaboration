-- A direct message waits seven days. Fifteen minutes after sending, its sender
-- is told once that it still waits (messages R10).
--
-- cancel_due_at stays the one mark a direct message is next due at. It starts at
-- still_waiting_due_at and moves to the deadline mark when that notice is
-- recorded. Rows accepted before this migration owe no notice, so both new
-- columns stay NULL and cancel_due_at is already their deadline mark.
ALTER TABLE mail_messages ADD COLUMN still_waiting_due_at TEXT;
ALTER TABLE mail_messages ADD COLUMN still_waiting_notified_at TEXT;

-- The indexed predicate excludes valid settlements and leaves malformed ones
-- visible to the same typed row decoder used by status, offers and applying.
-- The candidate view repeats it word for word, so its reads can use this index.
DROP INDEX messages_cancel_due;
CREATE INDEX messages_cancel_due ON mail_messages(cancel_due_at)
WHERE message_kind = 'direct' AND state IN ('queued','delivered')
  AND (deadline_settled_at IS NULL OR NOT COALESCE(
      strftime('%Y-%m-%dT%H:%M:%fZ', CASE WHEN delivery_window_ends_at GLOB '????-??-??T??:??:??.???Z' THEN delivery_window_ends_at END) = delivery_window_ends_at
      AND strftime('%Y-%m-%dT%H:%M:%fZ', CASE WHEN cancel_due_at GLOB '????-??-??T??:??:??.???Z' THEN cancel_due_at END) = cancel_due_at
      AND delivery_window_ends_at >= created_at
      AND cancel_due_at >= delivery_window_ends_at
      AND (unixepoch(CASE WHEN cancel_due_at GLOB '????-??-??T??:??:??.???Z' THEN cancel_due_at END) * 1000 + CAST(substr(cancel_due_at, 21, 3) AS INTEGER)) - (unixepoch(CASE WHEN delivery_window_ends_at GLOB '????-??-??T??:??:??.???Z' THEN delivery_window_ends_at END) * 1000 + CAST(substr(delivery_window_ends_at, 21, 3) AS INTEGER)) < 300000
      AND (unixepoch(CASE WHEN cancel_due_at GLOB '????-??-??T??:??:??.???Z' THEN cancel_due_at END) * 1000 + CAST(substr(cancel_due_at, 21, 3) AS INTEGER)) % 300000 = 0
      AND abs((unixepoch(CASE WHEN cancel_due_at GLOB '????-??-??T??:??:??.???Z' THEN cancel_due_at END) * 1000 + CAST(substr(cancel_due_at, 21, 3) AS INTEGER))) <= 9223372036854
      AND strftime('%Y-%m-%dT%H:%M:%fZ', CASE WHEN deadline_settled_at GLOB '????-??-??T??:??:??.???Z' THEN deadline_settled_at END) = deadline_settled_at
      AND deadline_settled_at >= cancel_due_at
      AND abs((unixepoch(CASE WHEN deadline_settled_at GLOB '????-??-??T??:??:??.???Z' THEN deadline_settled_at END) * 1000 + CAST(substr(deadline_settled_at, 21, 3) AS INTEGER))) <= 9223372036854
      AND (still_waiting_due_at IS NULL AND still_waiting_notified_at IS NULL OR COALESCE(
          strftime('%Y-%m-%dT%H:%M:%fZ', CASE WHEN still_waiting_due_at GLOB '????-??-??T??:??:00.000Z' THEN still_waiting_due_at END) = still_waiting_due_at
          AND unixepoch(CASE WHEN still_waiting_due_at GLOB '????-??-??T??:??:00.000Z' THEN still_waiting_due_at END) % 300 = 0
          AND still_waiting_due_at < delivery_window_ends_at
          AND strftime('%Y-%m-%dT%H:%M:%fZ', CASE WHEN still_waiting_notified_at GLOB '????-??-??T??:??:??.???Z' THEN still_waiting_notified_at END) = still_waiting_notified_at
          AND still_waiting_notified_at >= still_waiting_due_at
        , 0))
    , 0));

-- The active mark is the still-waiting mark until that notice is recorded, and
-- the first five-minute mark at or after the cutoff from then on. Any other
-- mark reads as occurrence 0, so the typed row decoder reports it at once.
-- Every due mark is read through this expression, so it stays short.
DROP VIEW direct_message_due_candidates;
CREATE VIEW direct_message_due_candidates AS
SELECT message_id,
       CASE
         WHEN strftime('%Y-%m-%dT%H:%M:00.000Z', cancel_due_at) = cancel_due_at
          AND strftime('%Y-%m-%dT%H:%M:%fZ', delivery_window_ends_at) = delivery_window_ends_at
          AND unixepoch(cancel_due_at) % 300 = 0
          AND abs(unixepoch(cancel_due_at) * 1000) <= 9223372036854
          AND CASE WHEN still_waiting_notified_at IS NOT NULL OR still_waiting_due_at IS NULL
            THEN cancel_due_at >= delivery_window_ends_at
              AND cancel_due_at < strftime('%Y-%m-%dT%H:%M:%fZ', delivery_window_ends_at, '+300 seconds')
            ELSE cancel_due_at = still_waiting_due_at AND cancel_due_at < delivery_window_ends_at
          END
         THEN unixepoch(cancel_due_at) * 1000 ELSE 0
       END AS occurrence_ms
FROM mail_messages
WHERE message_kind = 'direct' AND state IN ('queued','delivered')
  AND (deadline_settled_at IS NULL OR NOT COALESCE(
      strftime('%Y-%m-%dT%H:%M:%fZ', CASE WHEN delivery_window_ends_at GLOB '????-??-??T??:??:??.???Z' THEN delivery_window_ends_at END) = delivery_window_ends_at
      AND strftime('%Y-%m-%dT%H:%M:%fZ', CASE WHEN cancel_due_at GLOB '????-??-??T??:??:??.???Z' THEN cancel_due_at END) = cancel_due_at
      AND delivery_window_ends_at >= created_at
      AND cancel_due_at >= delivery_window_ends_at
      AND (unixepoch(CASE WHEN cancel_due_at GLOB '????-??-??T??:??:??.???Z' THEN cancel_due_at END) * 1000 + CAST(substr(cancel_due_at, 21, 3) AS INTEGER)) - (unixepoch(CASE WHEN delivery_window_ends_at GLOB '????-??-??T??:??:??.???Z' THEN delivery_window_ends_at END) * 1000 + CAST(substr(delivery_window_ends_at, 21, 3) AS INTEGER)) < 300000
      AND (unixepoch(CASE WHEN cancel_due_at GLOB '????-??-??T??:??:??.???Z' THEN cancel_due_at END) * 1000 + CAST(substr(cancel_due_at, 21, 3) AS INTEGER)) % 300000 = 0
      AND abs((unixepoch(CASE WHEN cancel_due_at GLOB '????-??-??T??:??:??.???Z' THEN cancel_due_at END) * 1000 + CAST(substr(cancel_due_at, 21, 3) AS INTEGER))) <= 9223372036854
      AND strftime('%Y-%m-%dT%H:%M:%fZ', CASE WHEN deadline_settled_at GLOB '????-??-??T??:??:??.???Z' THEN deadline_settled_at END) = deadline_settled_at
      AND deadline_settled_at >= cancel_due_at
      AND abs((unixepoch(CASE WHEN deadline_settled_at GLOB '????-??-??T??:??:??.???Z' THEN deadline_settled_at END) * 1000 + CAST(substr(deadline_settled_at, 21, 3) AS INTEGER))) <= 9223372036854
      AND (still_waiting_due_at IS NULL AND still_waiting_notified_at IS NULL OR COALESCE(
          strftime('%Y-%m-%dT%H:%M:%fZ', CASE WHEN still_waiting_due_at GLOB '????-??-??T??:??:00.000Z' THEN still_waiting_due_at END) = still_waiting_due_at
          AND unixepoch(CASE WHEN still_waiting_due_at GLOB '????-??-??T??:??:00.000Z' THEN still_waiting_due_at END) % 300 = 0
          AND still_waiting_due_at < delivery_window_ends_at
          AND strftime('%Y-%m-%dT%H:%M:%fZ', CASE WHEN still_waiting_notified_at GLOB '????-??-??T??:??:??.???Z' THEN still_waiting_notified_at END) = still_waiting_notified_at
          AND still_waiting_notified_at >= still_waiting_due_at
        , 0))
    , 0));

DROP VIEW direct_message_due_rows;
CREATE VIEW direct_message_due_rows(due_lane, is_subject, subject_key, occurrence_ms, due_at_ms, contributes_to_alarm) AS
WITH source_attempt AS (
  SELECT 1 AS control_present, due_at_ms FROM engine_due_attempt_controls
  WHERE machine_kind='engine_source' AND subject_key='direct_message'
)
SELECT 'on_grid', 1, s.message_id, s.occurrence_ms,
       CASE WHEN a.uses_subject_attempt = 1 THEN a.due_at_ms ELSE s.occurrence_ms END,
       source_attempt.control_present IS NULL
FROM direct_message_due_candidates s
LEFT JOIN engine_due_attempt_controls a
  ON a.machine_kind='direct_message' AND a.subject_key=s.message_id
LEFT JOIN source_attempt ON 1
WHERE COALESCE(a.retired,0)=0
UNION ALL
SELECT 'on_grid', 0, NULL, NULL, due_at_ms, 1 FROM source_attempt;
