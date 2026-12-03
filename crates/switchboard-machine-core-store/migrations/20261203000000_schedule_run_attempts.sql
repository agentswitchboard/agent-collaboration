-- A start claim is kept before the Router can dispatch the prompt.
CREATE TABLE schedule_run_attempts (
    run_id TEXT PRIMARY KEY NOT NULL,
    attempt INTEGER NOT NULL,
    outcomes_json TEXT NOT NULL,
    acknowledged_count INTEGER NOT NULL DEFAULT 0,
    pending_delivery INTEGER NOT NULL DEFAULT 0 CHECK (pending_delivery IN (0, 1)),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX schedule_run_attempts_retention ON schedule_run_attempts(updated_at);
CREATE INDEX schedule_run_attempts_pending
    ON schedule_run_attempts(updated_at, run_id)
    WHERE pending_delivery = 1;
