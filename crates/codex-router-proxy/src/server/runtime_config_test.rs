use super::{
    LoopbackBindAddress, LoopbackRouterRuntime, LoopbackRouterRuntimeConfig, MaintenanceHint,
    RouteBand, UpstreamEndpoint, offer_session_maintenance,
};
use codex_router_core::ids::{AccountId, ReservationId};
use codex_router_core::provider::Provider;
use codex_router_state::account::{AccountRecord, AccountStatus};
use std::sync::atomic::AtomicU64;
use std::sync::mpsc;
use std::time::Duration;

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

#[test]
fn runtime_defers_expired_history_to_next_period_and_keeps_exact_cutoff() {
    const PERIOD: u64 = 300;
    const START: u64 = 10 * 86_400;
    const CUTOFF: u64 = START - 7 * 86_400;
    let directory = tempfile::tempdir().expect("maintenance fixture directory");
    let config = LoopbackRouterRuntimeConfig::new_tokenless(
        LoopbackBindAddress::new("127.0.0.1", 0).expect("loopback bind"),
        UpstreamEndpoint::new("http://127.0.0.1:1/v1").expect("unused upstream"),
        directory.path().join("state.sqlite"),
        directory.path().join("secrets"),
    )
    .with_quota_clock(START, PERIOD);
    let (sender, completions) = mpsc::channel();
    let router =
        LoopbackRouterRuntime::start_for_test_with_maintenance_completion_sender(config, sender)
            .expect("router should start");
    let runtime = router.runtime.as_ref().expect("router runtime");

    // The actor runs hints in order. The last route fences all responses work,
    // including a compaction incorrectly queued after the responses refresh.
    let wait_for_batch = |last_class: &str| {
        let mut compactions = 0;
        loop {
            let completion = completions
                .recv_timeout(Duration::from_secs(1))
                .expect("runtime maintenance should complete");
            if completion.route_band() == "responses"
                && completion.maintenance_class() == "active_session_history_compaction"
            {
                compactions += 1;
            }
            if completion.route_band() == RouteBand::MemoriesTraceSummarize.as_str()
                && completion.maintenance_class() == last_class
            {
                return compactions;
            }
        }
    };
    assert_eq!(wait_for_batch("active_session_history_compaction"), 1);

    runtime.block_on(async {
        let store = &router.provider_error_state_store;
        let account = AccountId::new("acct_history").expect("fixture account");
        store
            .upsert_account(&AccountRecord::new(
                Provider::Openai,
                account.clone(),
                "history",
                AccountStatus::Enabled,
            ))
            .await
            .expect("persist account");
        for (id, end) in [("expired", CUTOFF + 1), ("boundary", CUTOFF + PERIOD)] {
            let reservation = ReservationId::new(id);
            store
                .record_active_client_acquired(
                    "responses",
                    "fixture",
                    &reservation,
                    &account,
                    end - 1,
                    1,
                )
                .await
                .expect("persist acquisition");
            store
                .record_active_client_released("responses", "fixture", &reservation, end)
                .await
                .expect("persist release");
        }
    });
    let remaining_events = || {
        runtime
            .block_on(
                router
                    .selection_state_store
                    .active_session_events_for_route_band("responses"),
            )
            .expect("read persisted history")
            .into_iter()
            .map(|event| event.reservation_id().as_str().to_owned())
            .collect::<Vec<_>>()
    };

    router.enqueue_runtime_maintenance_hints(START + PERIOD - 1);
    assert_eq!(wait_for_batch("active_session_rollup_refresh"), 0);
    assert_eq!(
        remaining_events(),
        ["expired", "expired", "boundary", "boundary"]
    );

    router.enqueue_runtime_maintenance_hints(START + PERIOD);
    assert_eq!(wait_for_batch("active_session_history_compaction"), 1);
    assert_eq!(remaining_events(), ["boundary", "boundary"]);
}

/// The accounts for a model request are chosen from this store while its client waits.
#[test]
fn a_running_proxy_does_not_wait_for_a_lock_when_it_chooses_an_account() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let config = LoopbackRouterRuntimeConfig::new_tokenless(
        LoopbackBindAddress::new("127.0.0.1", 0).expect("loopback bind"),
        UpstreamEndpoint::new("http://127.0.0.1:1/v1").expect("unused upstream"),
        directory.path().join("state.sqlite"),
        directory.path().join("secrets"),
    );
    let (sender, _completions) = mpsc::channel();
    let router =
        LoopbackRouterRuntime::start_for_test_with_maintenance_completion_sender(config, sender)
            .expect("router should start");
    let runtime = router.runtime.as_ref().expect("router runtime");

    let lock_wait_ms: i64 = runtime.block_on(async {
        let mut connection = router
            .selection_state_store
            .acquire_connection_for_test()
            .await
            .expect("a connection");
        sqlx::query_scalar("PRAGMA busy_timeout")
            .fetch_one(&mut *connection)
            .await
            .expect("SQLite tells its wait")
    });

    assert_eq!(lock_wait_ms, 0);
}
