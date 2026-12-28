-- NULL for entries paused before reasons were recorded.
ALTER TABLE session_waiting_prompts ADD COLUMN hold_reason TEXT NULL;
