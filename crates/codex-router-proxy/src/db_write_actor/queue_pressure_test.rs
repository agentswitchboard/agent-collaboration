use super::*;
#[tokio::test]
async fn active_mirror_queue_pressure_does_not_consume_provider_exhaustion_capacity() {
    let repository = Arc::new(BlockingDbWriteRepository::default());
    let actor = DbWriteActor::start(repository.clone(), 1);
    let account_id = account_id("acct_actor_quota_reserved_capacity");
    let active_reservation_id = ReservationId::new("reservation_active_pressure");

    let active_in_flight_result = actor.try_enqueue(DbWriteCommand::active_client_acquired(
        RouteBand::Responses,
        "process-runtime".to_owned(),
        active_reservation_id.clone(),
        account_id.clone(),
        1_000,
        2,
    ));
    assert_eq!(active_in_flight_result, DbWriteEnqueueResult::Enqueued);
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        repository.entered.notified(),
    )
    .await
    .unwrap_or_else(|_elapsed| panic!("actor should enter blocked active mirror write"));

    let active_queued_result = actor.try_enqueue(DbWriteCommand::active_client_released(
        RouteBand::Responses,
        "process-runtime".to_owned(),
        active_reservation_id,
        1_001,
    ));
    assert_eq!(active_queued_result, DbWriteEnqueueResult::Enqueued);

    let provider_result = actor.try_enqueue(DbWriteCommand::provider_quota_exhausted(
        account_id,
        RouteBand::Responses,
        ProviderErrorClassification::AccountQuotaExhausted,
        1_002,
    ));

    assert_eq!(provider_result, DbWriteEnqueueResult::Enqueued);

    repository.release.notify_waiters();
    actor.shutdown().await;
}

#[tokio::test]
async fn active_mirror_queue_pressure_does_not_consume_affinity_owner_capacity() {
    let repository = Arc::new(BlockingDbWriteRepository::default());
    let queue_health = RouteBandQueueHealth::default();
    let actor = DbWriteActor::start_on_handle(
        &tokio::runtime::Handle::current(),
        repository.clone(),
        queue_health.clone(),
        1,
    );
    let account_id = account_id("acct_affinity_reserved_capacity");
    let active_reservation_id = ReservationId::new("reservation_active_affinity_pressure");

    let active_in_flight_result = actor.try_enqueue(DbWriteCommand::active_client_acquired(
        RouteBand::Responses,
        "process-runtime".to_owned(),
        active_reservation_id.clone(),
        account_id.clone(),
        1_000,
        2,
    ));
    assert_eq!(active_in_flight_result, DbWriteEnqueueResult::Enqueued);
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        repository.entered.notified(),
    )
    .await
    .unwrap_or_else(|_elapsed| panic!("actor should enter blocked active mirror write"));

    let active_queued_result = actor.try_enqueue(DbWriteCommand::active_client_released(
        RouteBand::Responses,
        "process-runtime".to_owned(),
        active_reservation_id,
        1_001,
    ));
    assert_eq!(active_queued_result, DbWriteEnqueueResult::Enqueued);

    let affinity_owner = PreviousResponseAffinityOwnerRecord::new(
        AffinityKeyHash::new("b".repeat(64))
            .unwrap_or_else(|error| panic!("test affinity hash should validate: {error}")),
        account_id,
        7,
        RouteBand::Responses,
        AffinitySourceTransport::HttpSse,
        1_002,
    );
    let affinity_result = actor.try_enqueue(DbWriteCommand::previous_response_affinity_owner(
        affinity_owner,
    ));

    assert_eq!(affinity_result, DbWriteEnqueueResult::Enqueued);
    route_band_queue_health_allows_selection(&queue_health, RouteBand::Responses).unwrap_or_else(
        |error| {
            panic!("best-effort active mirror pressure must not degrade affinity routing: {error}")
        },
    );

    repository.release.notify_waiters();
    actor.shutdown().await;
}

#[tokio::test]
async fn session_affinity_queue_pressure_does_not_consume_affinity_owner_capacity() {
    let repository = Arc::new(BlockingDbWriteRepository::default());
    let actor = DbWriteActor::start(repository.clone(), 1);

    assert_eq!(
        actor.try_enqueue(DbWriteCommand::session_account_affinity(
            RouteBand::Responses,
            SessionAccountAffinity::new(
                codex_router_core::provider::Provider::Openai,
                "session-blocking",
                account_id("acct_session_blocking"),
                1_000,
            ),
        )),
        DbWriteEnqueueResult::Enqueued
    );
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        repository.entered.notified(),
    )
    .await
    .unwrap_or_else(|_elapsed| panic!("session affinity write should block the actor"));
    assert_eq!(
        actor.try_enqueue(DbWriteCommand::session_account_affinity(
            RouteBand::Responses,
            SessionAccountAffinity::new(
                codex_router_core::provider::Provider::Openai,
                "session-queued",
                account_id("acct_session_queued"),
                1_001,
            ),
        )),
        DbWriteEnqueueResult::Enqueued
    );
    let owner = PreviousResponseAffinityOwnerRecord::new(
        AffinityKeyHash::new("b".repeat(64))
            .unwrap_or_else(|error| panic!("test affinity hash should validate: {error}")),
        account_id("acct_affinity_separate_capacity"),
        1,
        RouteBand::Responses,
        AffinitySourceTransport::HttpSse,
        1_002,
    );

    assert_eq!(
        actor.try_enqueue(DbWriteCommand::previous_response_affinity_owner(owner)),
        DbWriteEnqueueResult::Enqueued,
        "session refresh pressure must not consume critical affinity-owner capacity"
    );

    repository.release.notify_waiters();
    actor.shutdown().await;
}

#[tokio::test]
async fn closed_session_affinity_queue_does_not_close_critical_affinity_queue() {
    let repository = Arc::new(RecordingDbWriteRepository::default());
    let actor = DbWriteActor::start(repository, 1);
    let session_task = actor
        .session_affinity_task
        .lock()
        .unwrap_or_else(|error| panic!("session task lock should hold: {error}"))
        .take()
        .unwrap_or_else(|| panic!("session scheduler task should exist"));
    session_task.abort();
    let _join_result = session_task.await;

    assert_eq!(
        actor.try_enqueue(DbWriteCommand::session_account_affinity(
            RouteBand::Responses,
            SessionAccountAffinity::new(
                codex_router_core::provider::Provider::Openai,
                "session-closed-optional-queue",
                account_id("acct_session_closed"),
                1_000,
            ),
        )),
        DbWriteEnqueueResult::ClosedDegraded
    );
    let owner = PreviousResponseAffinityOwnerRecord::new(
        AffinityKeyHash::new("c".repeat(64))
            .unwrap_or_else(|error| panic!("test affinity hash should validate: {error}")),
        account_id("acct_critical_still_open"),
        1,
        RouteBand::Responses,
        AffinitySourceTransport::HttpSse,
        1_001,
    );

    assert_eq!(
        actor.try_enqueue(DbWriteCommand::previous_response_affinity_owner(owner)),
        DbWriteEnqueueResult::Enqueued
    );
    assert!(
        route_band_queue_health_allows_selection(
            &actor.route_band_queue_health,
            RouteBand::Responses,
        )
        .is_ok()
    );

    actor.shutdown().await;
}
