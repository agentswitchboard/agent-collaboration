use super::{MaintenanceHint, RouteBand, offer_session_maintenance};
use std::sync::atomic::AtomicU64;

#[test]
fn burst_keeps_every_refresh_but_offers_history_cleanup_once_per_period() {
    let last_period = AtomicU64::new(u64::MAX);
    let start = 7 * 86_400;
    let check_offers = |now, cleanup_due| {
        let mut offered = Vec::new();
        offer_session_maintenance(&last_period, now, |hint| offered.push(hint));
        let bucket = now - now % 300;
        let mut expected = Vec::new();
        for route_band in [
            RouteBand::Responses,
            RouteBand::ResponsesCompact,
            RouteBand::Models,
            RouteBand::MemoriesTraceSummarize,
        ] {
            expected.push(MaintenanceHint::CleanupStaleActiveClients {
                route_band,
                stale_before_unix_seconds: now - 600,
            });
            expected.push(MaintenanceHint::RefreshActiveSessionRollups {
                route_band,
                interval_start_unix_seconds: bucket,
                interval_end_unix_seconds: bucket + 300,
                bucket_seconds: 300,
            });
            if cleanup_due {
                expected.push(MaintenanceHint::ApplyActiveSessionRetention {
                    route_band,
                    retain_after_unix_seconds: now - start,
                });
                expected.push(MaintenanceHint::CompactActiveSessionHistory {
                    route_band,
                    compact_before_unix_seconds: now - start,
                });
            }
        }
        assert_eq!(offered, expected, "connection at {now}");
    };

    for offset in 0..50 {
        check_offers(start + offset, offset == 0);
    }
    check_offers(start + 299, false);
    check_offers(start + 300, true);
    check_offers(start + 299, false);
    check_offers(start + 301, false);
}
