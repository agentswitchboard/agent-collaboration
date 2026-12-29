ALTER TABLE schedule_run_attempts ADD COLUMN session_id TEXT;
ALTER TABLE schedule_run_attempts ADD COLUMN endpoint_id TEXT;
ALTER TABLE schedule_run_attempts ADD COLUMN turn_id TEXT;
ALTER TABLE schedule_run_attempts ADD COLUMN deadline_at_ms INTEGER;
ALTER TABLE schedule_run_attempts
    ADD COLUMN recovery_pending INTEGER NOT NULL DEFAULT 0 CHECK (recovery_pending IN (0, 1));

-- Acknowledgement ends delivery, but the accepted turn still needs a terminal outcome.
UPDATE schedule_run_attempts
SET recovery_pending = 1
WHERE CASE WHEN json_valid(outcomes_json) THEN
    json_array_length(outcomes_json) = 1
    AND json_extract(outcomes_json, '$[0].kind') = 'turnAccepted'
END;

CREATE INDEX schedule_run_attempts_recovery_pending
    ON schedule_run_attempts(recovery_pending)
    WHERE recovery_pending = 1;
