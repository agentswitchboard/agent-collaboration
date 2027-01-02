-- Preserve original hours for older readers. The old deadline was exclusive.
ALTER TABLE keep_warm_overrides ADD COLUMN max_pings INTEGER;
UPDATE keep_warm_overrides
SET max_pings = MAX(1, MIN(1000, ((for_hours * 60) - 1) / every_minutes))
WHERE enabled = 1 AND max_pings IS NULL AND every_minutes > 0 AND for_hours IS NOT NULL;

ALTER TABLE keep_warm_model_overrides ADD COLUMN max_pings INTEGER;
UPDATE keep_warm_model_overrides
SET max_pings = MAX(1, MIN(1000, ((for_hours * 60) - 1) / every_minutes))
WHERE enabled = 1 AND max_pings IS NULL AND every_minutes > 0 AND for_hours IS NOT NULL;
