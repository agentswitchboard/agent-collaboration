use super::*;
use http_body_util::BodyExt;
use sqlx::Connection;

#[tokio::test]
async fn degraded_queue_health_emits_static_rejection_and_keeps_503_body() {
    let (_temporary_directory, store) = open_local_migrated_store().await;
    let queue_health = super::RouteBandQueueHealth::default();
    super::mark_route_band_queue_degraded(
        &queue_health,
        RouteBand::Responses,
        super::RouteBandQueueDegradedReason::DbWriteQueueFull,
        1_000,
    )
    .unwrap_or_else(|error| panic!("queue health should degrade: {error}"));
    let selector = super::AsyncRepositoryBackedAccountSelector::new_with_runtime_dependencies(
        &store,
        super::AsyncAccountSelectorRuntimeState::new(
            super::RouteBandWeightedSelectors::default(),
            super::RouteBandAccountHolds::default(),
            super::RouteBandReservationBooks::default(),
            super::RouteBandRuntimeExhaustions::default(),
            queue_health,
        ),
        super::DEFAULT_ACCOUNT_HOLD_COOLDOWN_SECONDS,
        Arc::new(|| 1_000),
    );
    let request = crate::http_sse::HttpProxyRequest::new(
        crate::routes::Method::Post,
        "/v1/responses?query_private_marker",
    );

    let (captured_logs, result) = crate::test_log_capture::capture_log_output_async(async {
        selector
            .select_upstream_account(&request, TokenGeneration::new(1), None)
            .await
    })
    .await;

    assert!(
        captured_logs.contains("codex_router.selection_rejected"),
        "queue-health rejection should emit the independent selection diagnostic: {captured_logs}"
    );
    assert!(captured_logs.contains("selection.stage=\"queue_health\""));
    assert!(captured_logs.contains("error.class=\"sqlite\""));
    assert!(captured_logs.contains("route.band=\"responses\""));
    assert!(!captured_logs.contains("query_private_marker"));
    let error = result.expect_err("degraded queue health must continue to fail closed");
    assert!(matches!(
        &error,
        crate::http_sse::HttpProxyError::Selection {
            reason: super::QuotaAwareAccountSelectorError::StateUnavailable,
        }
    ));

    let response = crate::server::http_error_response(error);
    assert_eq!(response.status(), http::StatusCode::SERVICE_UNAVAILABLE);
    let response_body = response
        .into_body()
        .collect()
        .await
        .unwrap_or_else(|error| panic!("selection response body should collect: {error}"))
        .to_bytes();
    assert_eq!(
        response_body.as_ref(),
        br#"{"type":"error","status":503,"error":{"type":"codex_router_quota_state_unavailable","code":"codex_router_quota_state_unavailable","message":"codex-router cannot safely rotate accounts because quota state is unavailable."}}"#
    );
}

#[tokio::test]
async fn manual_pin_overrides_openai_floor_but_cannot_transfer_a_response() {
    use codex_router_core::affinity::{
        PreviousResponseId, RouterAffinityHashSecret, hash_previous_response_id,
    };
    use codex_router_state::{
        account_routing_policy::WeeklyQuotaFloorBasisPoints,
        affinity_owner::{AffinitySourceTransport, PreviousResponseAffinityOwnerRecord},
        quota_snapshot::{PersistedSelectorQuotaWindow, SelectorQuotaWindowStatus},
    };
    let (dir, store) = open_local_migrated_store().await;
    let owner = seed_eligible_account(&store, "owner").await;
    let target = seed_eligible_account(&store, "target").await;
    codex_router_state::sqlite::AsyncWeeklyQuotaFloorMutationStore::open(
        &dir.path().join("selection.sqlite"),
    )
    .await
    .expect("weekly floor store")
    .set_weekly_quota_floor_by_account_id(
        &target,
        Some(WeeklyQuotaFloorBasisPoints::new(1200).expect("floor")),
    )
    .await
    .expect("floor write");
    store
        .upsert_selector_quota_window(
            &PersistedSelectorQuotaWindow::new(
                target.clone(),
                "responses",
                604800,
                SelectorQuotaWindowStatus::Eligible,
            )
            .with_remaining_headroom(4)
            .with_observed_unix_seconds(1000)
            .with_reset_unix_seconds(605800),
        )
        .await
        .expect("weekly evidence");
    let secret = RouterAffinityHashSecret::new("0".repeat(64)).expect("fixture");
    let hash = hash_previous_response_id(
        &secret,
        &PreviousResponseId::new("resp_owned").expect("response"),
    )
    .expect("owner hash");
    store
        .write_previous_response_owner(&PreviousResponseAffinityOwnerRecord::new(
            hash,
            owner,
            1,
            RouteBand::Responses,
            AffinitySourceTransport::HttpSse,
            1000,
        ))
        .await
        .expect("owner");
    store
        .force_rebind_session_account_affinity(Provider::Openai, "manual", &target, 1000)
        .await
        .expect("rebind")
        .expect("target account");
    let selector = selector_with_runtime_state(&store, default_runtime_state());
    let fresh =
        responses_request().with_header(crate::headers::Header::new("session-id", "manual"));
    let continuation = fresh
        .clone()
        .with_body(br#"{"previous_response_id":"resp_owned"}"#.to_vec());
    assert!(matches!(
        selector
            .select_upstream_account(&continuation, TokenGeneration::new(1), Some(&secret))
            .await,
        Err(crate::http_sse::HttpProxyError::Selection {
            reason: super::QuotaAwareAccountSelectorError::AffinityOwnerUnavailable
        })
    ));
    let selected = selector
        .select_upstream_account(&fresh, TokenGeneration::new(1), None)
        .await
        .expect("fresh turn");
    assert_eq!(selected.account_id(), &target);
    assert_eq!(selected.selection_reason(), "manual_session_affinity");
}

#[tokio::test]
async fn cached_manual_pin_survives_more_than_seventy_five_idle_minutes() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let (_dir, store) = open_local_migrated_store().await;
    let _other = seed_eligible_account(&store, "account-a").await;
    let target = seed_eligible_account(&store, "account-b").await;
    store
        .force_rebind_session_account_affinity(
            codex_router_core::provider::Provider::Openai,
            "manual",
            &target,
            1000,
        )
        .await
        .expect("pin")
        .expect("account");
    let now = Arc::new(AtomicU64::new(1000));
    let clock = now.clone();
    let selector = super::AsyncRepositoryBackedAccountSelector::new_with_runtime_dependencies(
        &store,
        default_runtime_state(),
        super::DEFAULT_ACCOUNT_HOLD_COOLDOWN_SECONDS,
        Arc::new(move || clock.load(Ordering::SeqCst)),
    );
    let request =
        responses_request().with_header(crate::headers::Header::new("session-id", "manual"));
    for at in [1000, 5501] {
        now.store(at, Ordering::SeqCst);
        let selected = selector
            .select_upstream_account(&request, TokenGeneration::new(1), None)
            .await
            .expect("selection");
        assert_eq!(selected.account_id(), &target);
        assert_eq!(selected.selection_reason(), "manual_session_affinity");
    }
}
#[tokio::test]
async fn manual_pin_replaces_a_warm_cache_and_distinguishes_same_second_rejections() {
    use codex_router_core::{provider::Provider, routes::RouteBand};
    let (dir, proxy) = open_local_migrated_store().await;
    let host = codex_router_state::sqlite::AsyncSqliteStateStore::open(
        &dir.path().join("selection.sqlite"),
    )
    .await
    .expect("independent host pool");
    let a = seed_eligible_account(&proxy, "account-a").await;
    let b = seed_eligible_account(&proxy, "account-b").await;
    let runtime = default_runtime_state();
    let exhaustion = Arc::clone(&runtime.runtime_exhaustions);
    let selector = selector_with_runtime_state(&proxy, runtime);
    let request =
        responses_request().with_header(crate::headers::Header::new("session-id", "manual"));
    let select = async || {
        selector
            .select_upstream_account(&request, TokenGeneration::new(1), None)
            .await
            .expect("selection")
            .account_id()
            .clone()
    };
    let pick = async |account| {
        host.force_rebind_session_account_affinity(Provider::Openai, "manual", account, 1000)
            .await
            .expect("host write")
            .expect("existing account");
    };
    pick(&a).await;
    assert_eq!(select().await, a);
    super::mark_runtime_quota_exhausted(&exhaustion, RouteBand::Responses, b.clone(), 1000)
        .expect("before pick");
    pick(&b).await;
    assert_eq!(select().await, b);
    assert_eq!(select().await, b);
    super::mark_runtime_quota_exhausted(&exhaustion, RouteBand::Responses, b, 1000)
        .expect("after pick");
    assert_eq!(select().await, a);
    let released = host
        .load_session_account_affinity(Provider::Openai, "manual")
        .await
        .expect("load")
        .expect("released row");
    assert_eq!(released.manual_pin_set_at_unix_seconds(), None);
    assert_eq!(released.pin_version(), 3);
}

#[tokio::test]
async fn projection_failure_keeps_its_fixed_sqlite_error_class() {
    let (temporary_directory, store) = open_local_migrated_store().await;
    let database_path = temporary_directory.path().join("selection.sqlite");
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&database_path)
        .create_if_missing(true);
    let mut connection = sqlx::SqliteConnection::connect_with(&options)
        .await
        .unwrap_or_else(|error| panic!("local fixture connection should open: {error}"));
    sqlx::query("DROP TABLE account_routing_policies")
        .execute(&mut connection)
        .await
        .unwrap_or_else(|error| panic!("local projection table should be dropped: {error}"));
    connection
        .close()
        .await
        .unwrap_or_else(|error| panic!("local fixture connection should close: {error}"));
    let selector = selector_with_runtime_state(&store, default_runtime_state());
    let request = responses_request();

    let (captured_logs, result) = crate::test_log_capture::capture_log_output_async(async {
        selector
            .select_upstream_account(&request, TokenGeneration::new(1), None)
            .await
    })
    .await;

    assert!(captured_logs.contains("codex_router.selection_rejected"));
    assert!(captured_logs.contains("selection.stage=\"persisted_projection\""));
    assert!(captured_logs.contains("error.class=\"sqlite\""));
    assert!(matches!(
        result,
        Err(crate::http_sse::HttpProxyError::Selection {
            reason: super::QuotaAwareAccountSelectorError::StateUnavailable,
        })
    ));
}

#[tokio::test]
async fn corrupt_sqlite_account_emits_typed_class_without_account_payload() {
    let (temporary_directory, store) = open_local_migrated_store().await;
    let account_id = seed_eligible_account(&store, "acct_private_marker").await;
    let database_path = temporary_directory.path().join("selection.sqlite");
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&database_path)
        .create_if_missing(true);
    let mut connection = sqlx::SqliteConnection::connect_with(&options)
        .await
        .unwrap_or_else(|error| panic!("local fixture connection should open: {error}"));
    sqlx::query("UPDATE accounts SET label = ?, status = ? WHERE account_id = ?")
        .bind("label_private_marker")
        .bind("status_private_marker")
        .bind(account_id.as_str())
        .execute(&mut connection)
        .await
        .unwrap_or_else(|error| panic!("local test account should become corrupt: {error}"));
    connection
        .close()
        .await
        .unwrap_or_else(|error| panic!("local fixture connection should close: {error}"));
    let selector = selector_with_runtime_state(&store, default_runtime_state());

    let (captured_logs, result) = crate::test_log_capture::capture_log_output_async(async {
        selector
            .select_upstream_account(&responses_request(), TokenGeneration::new(1), None)
            .await
    })
    .await;

    assert!(captured_logs.contains("selection.stage=\"persisted_projection\""));
    assert!(captured_logs.contains("error.class=\"corrupt_account\""));
    assert!(!captured_logs.contains("acct_private_marker"));
    assert!(!captured_logs.contains("label_private_marker"));
    assert!(!captured_logs.contains("status_private_marker"));
    assert!(matches!(
        result,
        Err(crate::http_sse::HttpProxyError::Selection {
            reason: super::QuotaAwareAccountSelectorError::StateUnavailable,
        })
    ));
}

#[tokio::test]
async fn runtime_quarantine_lock_failure_is_separate_from_projection_failure() {
    let (_temporary_directory, store) = open_local_migrated_store().await;
    let runtime_exhaustions = super::RouteBandRuntimeExhaustions::default();
    let poisoned_runtime_exhaustions = Arc::clone(&runtime_exhaustions);
    let poison_result = std::thread::spawn(move || {
        let _guard = poisoned_runtime_exhaustions.lock().unwrap_or_else(|error| {
            panic!("runtime exhaustion lock should start healthy: {error}")
        });
        panic!("poison only the test runtime quarantine lock");
    })
    .join();
    assert!(poison_result.is_err());
    let runtime_state = super::AsyncAccountSelectorRuntimeState::new(
        super::RouteBandWeightedSelectors::default(),
        super::RouteBandAccountHolds::default(),
        super::RouteBandReservationBooks::default(),
        runtime_exhaustions,
        super::RouteBandQueueHealth::default(),
    );
    let selector = selector_with_runtime_state(&store, runtime_state);
    let request = responses_request();

    let (captured_logs, result) = crate::test_log_capture::capture_log_output_async(async {
        selector
            .select_upstream_account(&request, TokenGeneration::new(1), None)
            .await
    })
    .await;

    assert!(captured_logs.contains("codex_router.selection_rejected"));
    assert!(captured_logs.contains("selection.stage=\"runtime_quarantine\""));
    assert!(captured_logs.contains("error.class=\"lock_poisoned\""));
    assert!(matches!(
        result,
        Err(crate::http_sse::HttpProxyError::Selection {
            reason: super::QuotaAwareAccountSelectorError::SelectorStateUnavailable,
        })
    ));
}

#[tokio::test]
async fn missing_previous_response_owner_has_a_fixed_affinity_class() {
    let (_temporary_directory, store) = open_local_migrated_store().await;
    let selector = selector_with_runtime_state(&store, default_runtime_state());
    let request = responses_request()
        .with_body(br#"{"previous_response_id":"payload_private_marker"}"#.to_vec());
    let affinity_secret = codex_router_core::affinity::RouterAffinityHashSecret::new(
        "0000000000000000000000000000000000000000000000000000000000000000",
    )
    .unwrap_or_else(|error| panic!("test affinity secret should be valid: {error}"));

    let (captured_logs, result) = crate::test_log_capture::capture_log_output_async(async {
        selector
            .select_upstream_account(&request, TokenGeneration::new(1), Some(&affinity_secret))
            .await
    })
    .await;

    assert!(captured_logs.contains("codex_router.selection_rejected"));
    assert!(captured_logs.contains("selection.stage=\"previous_response_affinity\""));
    assert!(captured_logs.contains("error.class=\"affinity_owner_missing\""));
    assert!(!captured_logs.contains("payload_private_marker"));
    assert!(matches!(
        result,
        Err(crate::http_sse::HttpProxyError::Selection {
            reason: super::QuotaAwareAccountSelectorError::AffinityOwnerMissing,
        })
    ));
}

#[tokio::test]
async fn healthy_sqlite_selection_keeps_the_selected_account_without_rejection() {
    let (_temporary_directory, store) = open_local_migrated_store().await;
    let account_id = seed_eligible_account(&store, "acct_selection_diagnostics").await;
    let selector = selector_with_runtime_state(&store, default_runtime_state());
    let request = responses_request();

    let (captured_logs, result) = crate::test_log_capture::capture_log_output_async(async {
        selector
            .select_upstream_account(&request, TokenGeneration::new(1), None)
            .await
    })
    .await;

    let selected = result.unwrap_or_else(|error| panic!("healthy selector should select: {error}"));
    assert_eq!(selected.account_id(), &account_id);
    assert!(!captured_logs.contains("codex_router.selection_rejected"));
}

#[tokio::test]
async fn weighted_selector_lock_failure_is_named_as_a_selector_failure() {
    let (_temporary_directory, store) = open_local_migrated_store().await;
    let _account_id = seed_eligible_account(&store, "acct_weighted_selector_lock").await;
    let weighted_selectors = super::RouteBandWeightedSelectors::default();
    poison_mutex(Arc::clone(&weighted_selectors));
    let selector = selector_with_runtime_state(
        &store,
        super::AsyncAccountSelectorRuntimeState::new(
            weighted_selectors,
            super::RouteBandAccountHolds::default(),
            super::RouteBandReservationBooks::default(),
            super::RouteBandRuntimeExhaustions::default(),
            super::RouteBandQueueHealth::default(),
        ),
    );

    let (captured_logs, result) = crate::test_log_capture::capture_log_output_async(async {
        selector
            .select_upstream_account(&responses_request(), TokenGeneration::new(1), None)
            .await
    })
    .await;

    assert!(captured_logs.contains("selection.stage=\"weighted_selector\""));
    assert!(captured_logs.contains("error.class=\"lock_poisoned\""));
    assert!(matches!(
        result,
        Err(crate::http_sse::HttpProxyError::Selection {
            reason: super::QuotaAwareAccountSelectorError::SelectorStateUnavailable,
        })
    ));
}

#[tokio::test]
async fn account_hold_lock_failure_is_separate_from_weighted_selector_failure() {
    let (_temporary_directory, store) = open_local_migrated_store().await;
    let _account_id = seed_eligible_account(&store, "acct_account_hold_lock").await;
    let account_holds = super::RouteBandAccountHolds::default();
    poison_mutex(Arc::clone(&account_holds));
    let selector = selector_with_runtime_state(
        &store,
        super::AsyncAccountSelectorRuntimeState::new(
            super::RouteBandWeightedSelectors::default(),
            account_holds,
            super::RouteBandReservationBooks::default(),
            super::RouteBandRuntimeExhaustions::default(),
            super::RouteBandQueueHealth::default(),
        ),
    );

    let (captured_logs, result) = crate::test_log_capture::capture_log_output_async(async {
        selector
            .select_upstream_account(&responses_request(), TokenGeneration::new(1), None)
            .await
    })
    .await;

    assert!(captured_logs.contains("selection.stage=\"account_hold\""));
    assert!(captured_logs.contains("error.class=\"lock_poisoned\""));
    assert!(matches!(
        result,
        Err(crate::http_sse::HttpProxyError::Selection {
            reason: super::QuotaAwareAccountSelectorError::SelectorStateUnavailable,
        })
    ));
}

#[tokio::test]
async fn empty_sqlite_selection_emits_no_openai_configuration_class() {
    let (_temporary_directory, store) = open_local_migrated_store().await;
    let selector = selector_with_runtime_state(&store, default_runtime_state());

    let (captured_logs, result) = crate::test_log_capture::capture_log_output_async(async {
        selector
            .select_upstream_account(&responses_request(), TokenGeneration::new(1), None)
            .await
    })
    .await;

    assert!(captured_logs.contains("selection.stage=\"assessment\""));
    assert!(captured_logs.contains("error.class=\"no_openai_accounts_configured\""));
    assert!(matches!(
        result,
        Err(crate::http_sse::HttpProxyError::Selection {
            reason: super::QuotaAwareAccountSelectorError::NoConfiguredOpenaiAccounts,
        })
    ));
}

async fn open_local_migrated_store() -> (
    tempfile::TempDir,
    codex_router_state::sqlite::AsyncSqliteStateStore,
) {
    let temporary_directory = tempfile::tempdir()
        .unwrap_or_else(|error| panic!("temporary test directory should open: {error}"));
    let database_path = temporary_directory.path().join("selection.sqlite");
    let store = codex_router_state::sqlite::AsyncSqliteStateStore::open(&database_path)
        .await
        .unwrap_or_else(|error| panic!("local migrated selector state should open: {error}"));
    (temporary_directory, store)
}

async fn seed_eligible_account(
    store: &codex_router_state::sqlite::AsyncSqliteStateStore,
    account_id_value: &str,
) -> codex_router_core::ids::AccountId {
    let account_id = codex_router_core::ids::AccountId::new(account_id_value)
        .unwrap_or_else(|error| panic!("test account id should be valid: {error}"));
    let account = codex_router_state::account::AccountRecord::new(
        codex_router_core::provider::Provider::Openai,
        account_id.clone(),
        "selection diagnostics",
        codex_router_state::account::AccountStatus::Enabled,
    )
    .with_active_credential_generation(1);
    store
        .upsert_account(&account)
        .await
        .unwrap_or_else(|error| panic!("test account should persist: {error}"));
    for (window_seconds, effective) in [
        (
            codex_router_selection::burn_down::V1_SHORT_WINDOW_SECONDS,
            true,
        ),
        (
            codex_router_selection::burn_down::V1_WEEKLY_WINDOW_SECONDS,
            false,
        ),
    ] {
        let window = codex_router_state::quota_snapshot::PersistedSelectorQuotaWindow::new(
            account_id.clone(),
            "responses",
            window_seconds,
            codex_router_state::quota_snapshot::SelectorQuotaWindowStatus::Eligible,
        )
        .with_remaining_headroom(90)
        .with_effective(effective)
        .with_observed_unix_seconds(1_000)
        .with_reset_unix_seconds(1_000 + window_seconds);
        store
            .upsert_selector_quota_window(&window)
            .await
            .unwrap_or_else(|error| panic!("test selector window should persist: {error}"));
    }
    account_id
}

fn poison_mutex<TSend: Send + 'static>(mutex: Arc<Mutex<TSend>>) {
    let poison_result = std::thread::spawn(move || {
        let _guard = mutex
            .lock()
            .unwrap_or_else(|error| panic!("test mutex should start healthy: {error}"));
        panic!("poison only the test selector mutex");
    })
    .join();
    assert!(poison_result.is_err());
}

fn default_runtime_state() -> super::AsyncAccountSelectorRuntimeState {
    super::AsyncAccountSelectorRuntimeState::new(
        super::RouteBandWeightedSelectors::default(),
        super::RouteBandAccountHolds::default(),
        super::RouteBandReservationBooks::default(),
        super::RouteBandRuntimeExhaustions::default(),
        super::RouteBandQueueHealth::default(),
    )
}

fn selector_with_runtime_state<'a>(
    store: &'a codex_router_state::sqlite::AsyncSqliteStateStore,
    runtime_state: super::AsyncAccountSelectorRuntimeState,
) -> super::AsyncRepositoryBackedAccountSelector<
    'a,
    codex_router_state::sqlite::AsyncSqliteStateStore,
> {
    super::AsyncRepositoryBackedAccountSelector::new_with_runtime_dependencies(
        store,
        runtime_state,
        super::DEFAULT_ACCOUNT_HOLD_COOLDOWN_SECONDS,
        Arc::new(|| 1_000),
    )
}

fn responses_request() -> crate::http_sse::HttpProxyRequest {
    crate::http_sse::HttpProxyRequest::new(crate::routes::Method::Post, "/v1/responses")
}

#[tokio::test]
async fn manual_pin_released_by_concurrent_quota_observer_fails_over() {
    use codex_router_state::session_account_affinity::SessionAccountAffinity;
    let (_dir, store) = open_local_migrated_store().await;
    let primary = seed_eligible_account(&store, "primary").await;
    let fallback = seed_eligible_account(&store, "fallback").await;
    let picked = store
        .force_rebind_session_account_affinity(Provider::Openai, "manual", &primary, 1000)
        .await
        .expect("write")
        .expect("pin");
    let repo = SlowSelectionProjectionRepository::new_with_accounts(vec![
        primary.clone(),
        fallback.clone(),
    ]);
    let released = SessionAccountAffinity::with_pin_state(
        Provider::Openai,
        "manual",
        None,
        picked.pin_version() + 1,
        1000,
    );
    repo.persisted_affinities.lock().expect("pins").push(picked);
    repo.release_contention_pins
        .lock()
        .expect("race")
        .push_back(released);
    let runtime = default_runtime_state();
    let exhaustion = runtime.runtime_exhaustions.clone();
    let selector = AsyncRepositoryBackedAccountSelector::new_with_runtime_dependencies(
        &repo,
        runtime,
        DEFAULT_ACCOUNT_HOLD_COOLDOWN_SECONDS,
        Arc::new(|| 1000),
    );
    let request =
        responses_request().with_header(crate::headers::Header::new("session-id", "manual"));
    let select = async || {
        selector
            .select_upstream_account(&request, TokenGeneration::new(1), None)
            .await
            .expect("selection")
            .account_id()
            .clone()
    };
    assert_eq!(select().await, primary);
    mark_runtime_quota_exhausted(&exhaustion, RouteBand::Responses, primary, 1000).expect("429");
    assert_eq!(select().await, fallback);
    assert_eq!(
        repo.release_compare_and_set_count.load(Ordering::Relaxed),
        1
    );
}
