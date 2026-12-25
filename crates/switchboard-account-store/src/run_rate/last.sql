SELECT id, window_minutes, reset_at_ms, remaining_bps, observed_at_ms, created_at, updated_at
FROM quota_run_rate_observations INDEXED BY quota_by_profile_window_time
WHERE profile_id = ? AND window_minutes = ? AND reset_at_ms = ?
  AND observed_at_ms BETWEEN ? AND ?
ORDER BY observed_at_ms DESC, id DESC
LIMIT 1
