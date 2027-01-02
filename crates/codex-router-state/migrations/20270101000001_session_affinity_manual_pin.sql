ALTER TABLE session_account_affinities
    ADD COLUMN manual_pin INTEGER NOT NULL DEFAULT 0 CHECK (manual_pin IN (0, 1));
ALTER TABLE session_account_affinities
    ADD COLUMN manual_pin_set_at_unix_seconds INTEGER;

CREATE INDEX session_affinity_automatic_expiry
    ON session_account_affinities(last_seen_unix_seconds) WHERE manual_pin = 0;
