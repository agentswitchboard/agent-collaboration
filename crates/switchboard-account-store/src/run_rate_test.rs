use crate::{
    AccountStore, HARNESS_ACCOUNTS_DATABASE,
    store_test::{profile, set_step_counter},
};
use router_clock::ManualClock;
use sqlx::Row;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    AccountRouterHookEvent, AccountRouterHookPort, AdapterPortError as Error, ExhaustionScope,
    ObservationId, ProfileQuotaHealth, QuotaRunRateObservation, QuotaWindow, SessionPinStorePort,
};
use switchboard_account_controller::{
    AccountAdapterRegistry, AccountController, PoolRequest, PrincipalHealth, RuntimeStatus,
};
use workspace_ids::SessionRef;

const MINUTES: u32 = 300;
const START: i64 = 30_000_000;
const RESET: i64 = START + 300 * 60_000;
const NOW: i64 = START + 1_000_000;

async fn sample(store: &AccountStore, id: AccountProfileId, seed: u8, at: i64, reset: i64) {
    store
        .record_run_rate_observation(
            ObservationId::new_v7(at.unsigned_abs(), [seed; 10]),
            id,
            QuotaRunRateObservation {
                observed_at_ms: at,
                window_minutes: MINUTES,
                reset_at_ms: reset,
                remaining_bps: 9000 - u32::from(seed),
            },
            at,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn endpoints_break_ties_by_id_and_only_a_valid_interior_time_counts() {
    let dir = tempfile::tempdir().unwrap();
    let store = AccountStore::open(&dir.path().join(HARNESS_ACCOUNTS_DATABASE))
        .await
        .unwrap();
    let row = profile(1);
    store.save_profile(&row).await.unwrap();
    let id = row.profile_id;
    for (seed, at, reset) in [
        (1, START - 1, RESET),
        (2, START + 1, RESET + 1),
        (3, NOW + 1, RESET),
    ] {
        sample(&store, id, seed, at, reset).await;
    }
    let read = || store.load_run_rate_span(id, MINUTES, RESET, NOW);
    assert_eq!(read().await.unwrap(), None);
    for seed in [5, 4] {
        sample(&store, id, seed, START, RESET).await;
    }
    let tied = read().await.unwrap().unwrap();
    assert_eq!(
        (
            tied.first.remaining_bps,
            tied.last.remaining_bps,
            tied.has_middle
        ),
        (8996, 8995, false)
    );
    for seed in [7, 6] {
        sample(&store, id, seed, NOW, RESET).await;
    }
    let span = read().await.unwrap().unwrap();
    assert_eq!(
        (
            span.first.remaining_bps,
            span.last.remaining_bps,
            span.has_middle
        ),
        (8996, 8993, false)
    );
    sample(&store, id, 8, NOW - 1, RESET).await;
    assert!(read().await.unwrap().unwrap().has_middle);
    for (seed, at) in [(4, START), (7, NOW), (8, NOW - 1)] {
        let key = String::from(ObservationId::new_v7(at.unsigned_abs(), [seed; 10]));
        for remaining in [-1_i64, 8500] {
            let result =
                sqlx::query("UPDATE quota_run_rate_observations SET remaining_bps=? WHERE id=?")
                    .bind(remaining)
                    .bind(&key)
                    .execute(&mut *store.connection.lock().await)
                    .await
                    .unwrap();
            assert_eq!(result.rows_affected(), 1);
            assert_eq!(read().await.is_err(), remaining < 0);
        }
    }
}

async fn check_plans(store: &AccountStore, id: AccountProfileId) {
    for query in [
        include_str!("run_rate/first.sql"),
        include_str!("run_rate/last.sql"),
        include_str!("run_rate/middle.sql"),
    ] {
        let sql = format!("EXPLAIN QUERY PLAN {query}");
        let plan = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(String::from(id))
            .bind(i64::from(MINUTES))
            .bind(RESET)
            .bind(START)
            .bind(NOW)
            .fetch_all(&store.readers)
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.get::<String, _>("detail"))
            .collect::<Vec<_>>();
        eprintln!("{query} => {plan:?}");
        assert!(!plan.iter().any(|s| s.contains("SCAN")));
        assert!(plan.iter().any(|s| {
            s.contains(
                "SEARCH quota_run_rate_observations USING INDEX quota_by_profile_window_time",
            ) && s.contains(
                "(profile_id=? AND window_minutes=? AND observed_at_ms>? AND observed_at_ms<?)",
            )
        }));
    }
}

struct HealthyAccounts;
impl SessionPinStorePort for HealthyAccounts {
    async fn pinned_profile(&self, _: &SessionRef) -> Result<Option<AccountProfileId>, Error> {
        Err(Error::Unavailable)
    }
    async fn pin_if_absent(
        &self,
        _: &SessionRef,
        _: AccountProfileId,
    ) -> Result<AccountProfileId, Error> {
        Err(Error::Unavailable)
    }
    async fn session_harness(&self, _: &SessionRef) -> Result<AccountHarnessKind, Error> {
        Err(Error::Unavailable)
    }
}
impl AccountRouterHookPort for HealthyAccounts {
    async fn emit(&self, _: AccountRouterHookEvent) -> Result<(), Error> {
        Err(Error::Unavailable)
    }
}
impl AccountAdapterRegistry for HealthyAccounts {
    async fn runtime_status(&self, _: &AccountProfile) -> Result<RuntimeStatus, Error> {
        Ok(RuntimeStatus {
            principal: PrincipalHealth::Authenticated,
            runtime_alive: true,
            cooldown_until_ms: None,
        })
    }
    async fn initial_quota(&self, _: &AccountProfile) -> Result<ProfileQuotaHealth, Error> {
        Ok(ProfileQuotaHealth {
            observed_at_ms: NOW,
            ordinary_usage_allowed: Some(true),
            spend_control_reached: Some(false),
            windows: vec![QuotaWindow::from_minutes(MINUTES, 10, Some(RESET)).unwrap()],
            ..Default::default()
        })
    }
}

/// A range statement takes more steps the first time it runs on a connection: 12, 12 and 17 for
/// the three of a span. Which reader serves a call is a matter of timing, so both have run them
/// before anything is counted.
async fn warm_both_readers(store: &AccountStore, id: AccountProfileId) {
    let first = store.readers.acquire().await.unwrap();
    store
        .load_run_rate_span(id, MINUTES, RESET, NOW)
        .await
        .unwrap();
    // The reader that just served the span is the only idle one.
    let second = store.readers.acquire().await.unwrap();
    drop(first);
    store
        .load_run_rate_span(id, MINUTES, RESET, NOW)
        .await
        .unwrap();
    drop(second);
}

async fn selection_steps(history: i64) -> ([usize; 2], AccountProfileId) {
    let dir = tempfile::tempdir().unwrap();
    let store = AccountStore::open(&dir.path().join(HARNESS_ACCOUNTS_DATABASE))
        .await
        .unwrap();
    for seed in 1..=3 {
        let row = profile(seed);
        store.save_profile(&row).await.unwrap();
        sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?)
            INSERT INTO quota_run_rate_observations(id,profile_id,window_minutes,reset_at_ms,remaining_bps,observed_at_ms,created_at,updated_at)
            SELECT printf('019abcde-f002-7a23-8b45-%012x',i+?),?,300,?,9000,?-i,?-i,?-i FROM ids")
            .bind(history).bind(i64::from(seed)*history).bind(String::from(row.profile_id)).bind(START)
            .bind(START).bind(START).bind(START).execute(&mut *store.connection.lock().await).await.unwrap();
        for (step, at) in [(0, START), (1, START + 1), (2, NOW)] {
            sample(&store, row.profile_id, seed * 3 + step, at, RESET).await;
        }
    }
    let row = profile(1);
    check_plans(&store, row.profile_id).await;
    warm_both_readers(&store, row.profile_id).await;
    let counter = Arc::new(AtomicUsize::new(0));
    set_step_counter(&store, Some(&counter)).await;
    let clock = Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp_millis(NOW).unwrap(),
    ));
    let controller = AccountController::new(
        clock,
        || Ok([1; 10]),
        store,
        HealthyAccounts,
        HealthyAccounts,
        HealthyAccounts,
        10_000,
    );
    let scope = ExhaustionScope {
        harness: row.harness,
        machine_id: String::from(row.profile_id).parse().unwrap(),
        owner_person_id: row.owner_person_id,
    };
    let request = PoolRequest {
        scope: &scope,
        requester: &scope.owner_person_id,
        limit_id: None,
        active_sessions: &[],
    };
    counter.store(0, Ordering::Relaxed);
    let span = controller
        .store()
        .load_run_rate_span(row.profile_id, MINUTES, RESET, NOW)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            span.first.observed_at_ms,
            span.last.observed_at_ms,
            span.has_middle
        ),
        (START, NOW, true)
    );
    let read = counter.swap(0, Ordering::Relaxed);
    let selected = controller.select_for_new_session(&request).await.unwrap();
    let choice = counter.load(Ordering::Relaxed);
    set_step_counter(controller.store(), None).await;
    eprintln!("old rows per account={history} VM steps span={read} choice={choice}");
    assert!(read > 0 && choice >= 3 * read);
    ([read, choice], selected.profile_id())
}

#[tokio::test]
async fn span_and_three_account_choice_do_not_walk_prior_periods() {
    let (small, chosen) = selection_steps(100).await;
    for history in [5000, 20_000] {
        let (larger, selected) = selection_steps(history).await;
        assert_eq!(chosen, selected);
        for (a, b) in small.into_iter().zip(larger) {
            assert!(b < 2 * a, "{a} -> {b}");
        }
    }
}
