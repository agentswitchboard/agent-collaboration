use super::{
    AccountId, ActiveSessionEventKind, ActiveSessionInterval, AsyncSqliteStateStore,
    compute_active_session_rollups_from_intervals,
};
use crate::account::{AccountRecord, AccountStatus};
use crate::quota_snapshot::{
    PersistedQuotaHistoryObservation, PersistedSelectorQuotaWindow, SelectorQuotaWindowStatus,
};
use crate::selection_projection::project_route_band_selection_inputs_read_only;
use crate::sqlite::ACTIVE_SESSION_EVENT_RETENTION_SECONDS;
use codex_router_core::{ids::ReservationId, provider::Provider};
use codex_router_selection::burn_down::V1_WEEKLY_WINDOW_SECONDS;
use hegel::generators as gs;
use sqlx::sqlite::SqlitePoolOptions;

const BUCKET: u64 = 300;
const WEEK: u64 = 7 * 86_400;
const START: u64 = 2 * WEEK;
const END: u64 = START + 2 * BUCKET;
const CUTOFF: u64 = START - WEEK;
const ROUTES: [&str; 2] = ["responses", "models"];

async fn history_store() -> AsyncSqliteStateStore {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    crate::account_migrations::migrate(&pool).await.unwrap();
    let store = AsyncSqliteStateStore {
        database_path: ":memory:".into(),
        pool,
        read_only: false,
    };
    for label in ["first", "second", "removed"] {
        let account = AccountRecord::new(
            Provider::Openai,
            AccountId::new(label).unwrap(),
            label,
            AccountStatus::Enabled,
        )
        .with_active_credential_generation(1);
        store.upsert_account(&account).await.unwrap();
    }
    store
}

async fn acquire(
    store: &AsyncSqliteStateStore,
    route: &str,
    process: &str,
    key: &str,
    account: &str,
    at: u64,
) {
    store
        .record_active_client_acquired(
            route,
            process,
            &ReservationId::new(key),
            &AccountId::new(account).unwrap(),
            at,
            1,
        )
        .await
        .unwrap();
}

async fn release(store: &AsyncSqliteStateStore, route: &str, process: &str, key: &str, at: u64) {
    store
        .record_active_client_released(route, process, &ReservationId::new(key), at)
        .await
        .unwrap();
}

// The pre-change queries are the oracle. Project lease presence alongside each
// old open row so we can remove just the agreed difference, even after key reuse.
const OLD_ENDED: &str = "SELECT account_id, event_kind, session_started_unix_seconds,
        COALESCE(session_ended_unix_seconds, event_unix_seconds)
   FROM active_session_events
  WHERE route_band = ?1
    AND event_kind IN ('released', 'retired', 'stale_purged')
    AND session_started_unix_seconds < ?2
    AND COALESCE(session_ended_unix_seconds, event_unix_seconds) > ?3
  ORDER BY session_started_unix_seconds, id";
const OLD_OPEN: &str = "SELECT acquired.account_id, acquired.session_started_unix_seconds,
        EXISTS (SELECT 1 FROM active_client_leases l
                 WHERE l.route_band = acquired.route_band
                   AND l.process_run_id = acquired.process_run_id
                   AND l.reservation_id = acquired.reservation_id)
   FROM active_session_events acquired
  WHERE acquired.route_band = ?1
    AND acquired.event_kind = 'acquired'
    AND acquired.session_started_unix_seconds < ?2
    AND NOT EXISTS (
        SELECT 1
          FROM active_session_events terminal
         WHERE terminal.route_band = acquired.route_band
           AND terminal.process_run_id = acquired.process_run_id
           AND terminal.reservation_id = acquired.reservation_id
           AND terminal.event_kind IN ('released', 'retired', 'stale_purged')
           AND terminal.event_unix_seconds >= acquired.event_unix_seconds
    )
  ORDER BY acquired.session_started_unix_seconds, acquired.id";
const OLD_COMPACTION: &str = "DELETE FROM active_session_events AS event
  WHERE event.route_band = ?1
    AND (
        (event.event_kind IN ('released', 'retired', 'stale_purged')
         AND event.event_unix_seconds < ?2)
        OR (
            event.event_kind = 'acquired'
            AND EXISTS (
                SELECT 1
                  FROM active_session_events AS terminal
                 WHERE terminal.route_band = event.route_band
                   AND terminal.process_run_id = event.process_run_id
                   AND terminal.reservation_id = event.reservation_id
                   AND terminal.event_kind IN ('released', 'retired', 'stale_purged')
                   AND terminal.event_unix_seconds >= event.event_unix_seconds
                   AND terminal.event_unix_seconds < ?2
            )
        )
    )";

async fn original_intervals(
    store: &AsyncSqliteStateStore,
    route: &str,
    start: u64,
    end: u64,
) -> (Vec<ActiveSessionInterval>, Vec<ActiveSessionInterval>) {
    let ended = sqlx::query_as::<_, (String, String, i64, i64)>(OLD_ENDED)
        .bind(route)
        .bind(i64::try_from(end).unwrap())
        .bind(i64::try_from(start).unwrap())
        .fetch_all(&store.pool)
        .await
        .unwrap();
    let mut intervals = Vec::new();
    for (account, kind, from, until) in ended {
        intervals.push(ActiveSessionInterval {
            account_id: AccountId::new(account).unwrap(),
            start_unix_seconds: from.try_into().unwrap(),
            end_unix_seconds: until.try_into().unwrap(),
            terminal_event_kind: Some(ActiveSessionEventKind::parse(&kind).unwrap()),
        });
    }
    let open = sqlx::query_as::<_, (String, i64, bool)>(OLD_OPEN)
        .bind(route)
        .bind(i64::try_from(end).unwrap())
        .fetch_all(&store.pool)
        .await
        .unwrap();
    let mut excluded = Vec::new();
    for (account, from, leased) in open {
        let row = ActiveSessionInterval {
            account_id: AccountId::new(account).unwrap(),
            start_unix_seconds: from.try_into().unwrap(),
            end_unix_seconds: end,
            terminal_event_kind: None,
        };
        if !leased && row.start_unix_seconds + WEEK >= start {
            excluded.push(row);
        } else {
            intervals.push(row);
        }
    }
    (intervals, excluded)
}

#[tokio::test]
async fn backward_clock_release_hides_unleased_start_only_through_retention_boundary() {
    let store = history_store().await;
    acquire(&store, "responses", "p", "backward", "first", START).await;
    release(&store, "responses", "p", "backward", START - 1).await;
    assert_eq!(ACTIVE_SESSION_EVENT_RETENTION_SECONDS, WEEK);
    for (elapsed, expected) in [(0, 0), (WEEK, 0), (WEEK + 1, BUCKET)] {
        let from = START + elapsed;
        let until = from + BUCKET;
        let (mut original, excluded) = original_intervals(&store, "responses", from, until).await;
        original.extend(excluded);
        assert_eq!(original.len(), 1);
        assert_eq!(original[0].start_unix_seconds, START);
        assert_eq!(original[0].terminal_event_kind, None);

        store
            .refresh_active_session_rollups_for_interval("responses", from, until, BUCKET)
            .await
            .unwrap();
        let actual = store
            .active_session_rollups_for_route_band("responses", from, until)
            .await
            .unwrap();
        assert_eq!(
            actual
                .iter()
                .map(|row| row.active_session_seconds())
                .sum::<u64>(),
            expected
        );
    }
}

async fn seed_selection_window(store: &AsyncSqliteStateStore, account: &str) {
    let id = AccountId::new(account).unwrap();
    let reset = END + WEEK;
    let window = PersistedSelectorQuotaWindow::new(
        id.clone(),
        "responses",
        V1_WEEKLY_WINDOW_SECONDS,
        SelectorQuotaWindowStatus::Eligible,
    )
    .with_remaining_headroom(45)
    .with_reset_unix_seconds(reset)
    .with_effective(true)
    .with_observed_unix_seconds(END);
    store.upsert_selector_quota_window(&window).await.unwrap();
    for (at, headroom) in [(START, 50), (START + BUCKET, 48), (END, 45)] {
        let observation = PersistedQuotaHistoryObservation::new(
            id.clone(),
            account,
            "responses",
            V1_WEEKLY_WINDOW_SECONDS,
            at,
            headroom,
        )
        .with_reset_unix_seconds(reset);
        store
            .append_quota_history_observation(&observation)
            .await
            .unwrap();
    }
}

async fn compare_refresh(store: &AsyncSqliteStateStore, route: &str) -> usize {
    let (intervals, excluded) = original_intervals(store, route, START, END).await;
    let reference =
        compute_active_session_rollups_from_intervals(route, intervals, START, END, BUCKET);
    store
        .replace_active_session_rollups(route, START, END, BUCKET, reference)
        .await
        .unwrap();
    let expected = store
        .active_session_rollups_for_route_band(route, START, END)
        .await
        .unwrap();
    let projection = project_route_band_selection_inputs_read_only(store, route, END, WEEK)
        .await
        .unwrap();
    if route == "responses" {
        assert_eq!(projection.accounts().len(), 2);
        for account in projection.accounts() {
            assert!(
                account
                    .windows()
                    .iter()
                    .any(|w| w.per_connection_burn_basis_points_per_hour().is_some())
            );
        }
    }

    // An inert refresh must not pass by reading the reference rows back.
    store
        .purge_active_session_rollups_before(END + 1)
        .await
        .unwrap();
    store
        .refresh_active_session_rollups_for_interval(route, START, END, BUCKET)
        .await
        .unwrap();
    assert_eq!(
        store
            .active_session_rollups_for_route_band(route, START, END)
            .await
            .unwrap(),
        expected
    );
    assert_eq!(
        project_route_band_selection_inputs_read_only(store, route, END, WEEK)
            .await
            .unwrap(),
        projection
    );
    excluded.len()
}

async fn compare_compaction(store: &AsyncSqliteStateStore, route: &str) {
    const IDS: &str = "SELECT id FROM active_session_events ORDER BY id";
    let mut transaction = store.pool.begin().await.unwrap();
    sqlx::query(OLD_COMPACTION)
        .bind(route)
        .bind(i64::try_from(CUTOFF).unwrap())
        .execute(&mut *transaction)
        .await
        .unwrap();
    let expected = sqlx::query_scalar::<_, i64>(IDS)
        .fetch_all(&mut *transaction)
        .await
        .unwrap();
    transaction.rollback().await.unwrap();

    store
        .compact_completed_active_session_events_before(route, CUTOFF)
        .await
        .unwrap();
    let remaining = sqlx::query_scalar::<_, i64>(IDS)
        .fetch_all(&store.pool)
        .await
        .unwrap();
    assert_eq!(
        remaining, expected,
        "remaining event identities across all routes after {route}"
    );
}

#[derive(Clone, Copy, Debug)]
enum Operation {
    Acquire,
    Release,
    PurgeStale,
}

#[derive(Debug, Default)]
struct HistoryCoverage {
    compared: usize,
    with_exclusions: usize,
    equal_reacquisitions: usize,
    later_reacquisitions: usize,
    interior_bucket_ends: usize,
}

async fn seed_unleased_starts_with_reused_reservation(store: &AsyncSqliteStateStore) {
    // Each old start shares its reservation with leases on another route or in
    // another process, and its route and process with a different reservation.
    let [responses, models] = ROUTES;
    for (route, old_process, lease_process) in
        [(responses, "run-a", "run-b"), (models, "run-b", "run-a")]
    {
        acquire(store, route, lease_process, "legacy", "second", START).await;
        acquire(store, route, old_process, "other", "second", START).await;
        sqlx::query(
            "INSERT INTO active_session_events
            (account_id, route_band, process_run_id, logical_session_id, reservation_id, event_kind,
             event_unix_seconds, session_started_unix_seconds, transport_kind)
            VALUES ('first', ?1, ?2, 'legacy', 'legacy', 'acquired', ?3, ?3, 'unknown')",
        )
        .bind(route)
        .bind(old_process)
        .bind(i64::try_from(CUTOFF - 1).unwrap())
        .execute(&store.pool)
        .await
        .unwrap();
    }
}

async fn compare_history(case: &hegel::TestCase, coverage: &mut HistoryCoverage) {
    let store = history_store().await;
    for account in ["first", "second"] {
        seed_selection_window(&store, account).await;
    }
    // Keep an expired terminal pair after its account disappears. Normal account
    // removal erases the evidence this compaction check needs.
    acquire(&store, "responses", "p", "expired", "removed", CUTOFF - 2).await;
    release(&store, "responses", "p", "expired", CUTOFF - 1).await;
    acquire(&store, "responses", "p", "recent", "removed", START).await;
    release(&store, "responses", "p", "recent", END).await;
    sqlx::query("DELETE FROM accounts WHERE account_id = 'removed'")
        .execute(&store.pool)
        .await
        .unwrap();

    let count = case.draw(gs::integers::<u8>().max_value(20));
    for _ in 0..count {
        let route = case.draw(gs::sampled_from(ROUTES.to_vec()));
        let process = case.draw(gs::sampled_from(vec!["p", "other"]));
        let key = case.draw(gs::sampled_from(vec!["a", "b", "c"]));
        let at = case.draw(gs::sampled_from(vec![
            CUTOFF - 1,
            CUTOFF,
            CUTOFF + 1,
            START - 1,
            START,
            START + BUCKET,
            END - 1,
            END,
            case.draw(
                gs::integers::<u64>()
                    .min_value(CUTOFF - BUCKET)
                    .max_value(END + BUCKET),
            ),
        ]));
        match case.draw(gs::sampled_from(vec![
            Operation::Acquire,
            Operation::Release,
            Operation::PurgeStale,
        ])) {
            Operation::Acquire => {
                let account = case.draw(gs::sampled_from(vec!["first", "second"]));
                acquire(&store, route, process, key, account, at).await;
            }
            Operation::Release => release(&store, route, process, key, at).await,
            Operation::PurgeStale => {
                store
                    .active_client_counts_for_route_band(route, at, 0)
                    .await
                    .unwrap();
            }
        }
    }

    seed_unleased_starts_with_reused_reservation(&store).await;
    // Every history crosses the cutoff and a bucket edge. Reuse the same key
    // after its terminal, including at exactly the terminal timestamp.
    let mut excluded = 0;
    for route in ROUTES {
        let edge = case.draw(gs::sampled_from(vec![START, START + BUCKET, END]));
        for (key, purge_at) in [("expired-stale", CUTOFF - 1), ("stale", CUTOFF)] {
            acquire(&store, route, "fixed", key, "first", purge_at - 1).await;
            store
                .active_client_counts_for_route_band(route, purge_at, 0)
                .await
                .unwrap();
        }
        acquire(&store, route, "fixed", "same-second", "first", CUTOFF - 1).await;
        release(&store, route, "fixed", "same-second", CUTOFF - 1).await;
        // Compaction can delete the expired pair but must leave the later acquisition.
        acquire(&store, route, "fixed", "long", "first", CUTOFF - 3).await;
        release(&store, route, "fixed", "long", CUTOFF - 2).await;
        acquire(&store, route, "fixed", "long", "second", CUTOFF - 1).await;
        acquire(&store, route, "fixed", "reuse", "first", START).await;
        release(&store, route, "fixed", "reuse", edge).await;
        let next_start = case.draw(gs::sampled_from(vec![edge, edge + 1]));
        acquire(&store, route, "fixed", "reuse", "second", next_start).await;
        let release_at = case.draw(gs::sampled_from(vec![START - 1, START, START + 1]));
        acquire(&store, route, "fixed", "clock", "first", START).await;
        release(&store, route, "fixed", "clock", release_at).await;
        acquire(&store, route, "fixed", "live", "second", START).await;
        excluded += compare_refresh(&store, route).await;
        coverage.equal_reacquisitions += usize::from(next_start == edge && edge < END);
        coverage.later_reacquisitions += usize::from(next_start > edge && next_start < END);
        coverage.interior_bucket_ends += usize::from(edge == START + BUCKET);
    }
    for route in ROUTES {
        compare_compaction(&store, route).await;
    }
    store.pool.close().await;
    coverage.compared += 1;
    coverage.with_exclusions += usize::from(excluded > 0);
}

#[test]
fn generated_histories_preserve_rollups_selection_and_compaction_except_recent_unleased_starts() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut coverage = HistoryCoverage::default();
    hegel::Hegel::new(|case| {
        runtime.block_on(compare_history(&case, &mut coverage));
    })
    .settings(hegel::Settings::new().test_cases(100).seed(Some(103)))
    .run();
    eprintln!("{coverage:?}");
    assert!(coverage.with_exclusions > 0 && coverage.with_exclusions < coverage.compared);
    assert!(coverage.equal_reacquisitions > 0);
    assert!(coverage.later_reacquisitions > 0);
    assert!(coverage.interior_bucket_ends > 0);
}

#[path = "session_query_cost_test.rs"]
mod query_cost;
