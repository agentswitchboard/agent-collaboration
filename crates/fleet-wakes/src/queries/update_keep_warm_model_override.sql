UPDATE keep_warm_model_overrides SET enabled=?,every_minutes=?,for_hours=?,max_pings=?,updated_at=?
WHERE override_id=? AND enabled=? AND every_minutes IS ? AND for_hours IS ? AND max_pings IS ? AND updated_at=?
