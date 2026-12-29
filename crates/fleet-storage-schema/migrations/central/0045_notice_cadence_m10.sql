-- Change the default without rebuilding the parent of the actor foreign keys.
ALTER TABLE actor_identities RENAME COLUMN notice_cadence TO previous_notice_cadence;
ALTER TABLE actor_identities ADD COLUMN notice_cadence TEXT NOT NULL DEFAULT 'm10';
UPDATE actor_identities SET notice_cadence = previous_notice_cadence WHERE previous_notice_cadence <> 'm15';
ALTER TABLE actor_identities DROP COLUMN previous_notice_cadence;

CREATE INDEX IF NOT EXISTS wake_deliveries_retired_idx ON automation_wake_deliveries(delivery_id) WHERE state = 'retired';
