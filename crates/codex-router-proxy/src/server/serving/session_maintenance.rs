use super::{
    AtomicU64, MaintenanceHint, RouteBand, active_session_event_compaction_before,
    active_session_rollup_retention_cutoff, claim_maintenance_period,
};

pub(super) fn offer_session_maintenance(
    last_cleanup_period: &AtomicU64,
    now_unix_seconds: u64,
    mut offer: impl FnMut(MaintenanceHint),
) {
    const ROLLUP_BUCKET_SECONDS: u64 = 300;
    const ACTIVE_CLIENT_STALE_AFTER_SECONDS: u64 = 600;
    // Claim before offering, so even a full queue waits for the next bucket.
    let cleanup_due =
        claim_maintenance_period(last_cleanup_period, now_unix_seconds, ROLLUP_BUCKET_SECONDS);
    let interval_start_unix_seconds =
        now_unix_seconds.saturating_sub(now_unix_seconds % ROLLUP_BUCKET_SECONDS);
    let interval_end_unix_seconds = interval_start_unix_seconds + ROLLUP_BUCKET_SECONDS;
    for route_band in [
        RouteBand::Responses,
        RouteBand::ResponsesCompact,
        RouteBand::Models,
        RouteBand::MemoriesTraceSummarize,
    ] {
        offer(MaintenanceHint::CleanupStaleActiveClients {
            route_band,
            stale_before_unix_seconds: now_unix_seconds
                .saturating_sub(ACTIVE_CLIENT_STALE_AFTER_SECONDS),
        });
        offer(MaintenanceHint::RefreshActiveSessionRollups {
            route_band,
            interval_start_unix_seconds,
            interval_end_unix_seconds,
            bucket_seconds: ROLLUP_BUCKET_SECONDS,
        });
        if cleanup_due {
            offer(MaintenanceHint::ApplyActiveSessionRetention {
                route_band,
                retain_after_unix_seconds: active_session_rollup_retention_cutoff(now_unix_seconds),
            });
            offer(MaintenanceHint::CompactActiveSessionHistory {
                route_band,
                compact_before_unix_seconds: active_session_event_compaction_before(
                    now_unix_seconds,
                ),
            });
        }
    }
}
