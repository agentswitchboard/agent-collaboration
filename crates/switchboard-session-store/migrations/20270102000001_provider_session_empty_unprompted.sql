-- Retention prunes provider_operations, and a fork has no prompts of its own
-- despite its parent history. Only a fresh Router create can establish emptiness.
-- Existing sessions therefore start ineligible for recreation.
ALTER TABLE provider_session_records
    ADD COLUMN empty_unprompted INTEGER NOT NULL DEFAULT 0 CHECK (empty_unprompted IN (0, 1));
