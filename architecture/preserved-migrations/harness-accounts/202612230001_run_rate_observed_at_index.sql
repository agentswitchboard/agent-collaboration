CREATE INDEX quota_run_rate_by_observed_at
    ON quota_run_rate_observations (observed_at_ms, id);
