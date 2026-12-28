-- T-0286: Router-authored outbox writes (helper turn-ended notices and
-- cross-Mac account-exhaustion notices) carry notify_sender = 0 so the
-- minute outcome digest never injects an outcome entry back into the sender
-- session. Existing rows default to 1.
ALTER TABLE outbox_items
    ADD COLUMN notify_sender INTEGER NOT NULL DEFAULT 1 CHECK (notify_sender IN (0, 1));
