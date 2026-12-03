-- A start claim is kept before the Router can dispatch the prompt.
CREATE TABLE schedule_run_attempts (
    run_id TEXT PRIMARY KEY NOT NULL,
    attempt INTEGER NOT NULL,
    outcomes_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX schedule_run_attempts_retention ON schedule_run_attempts(updated_at);
