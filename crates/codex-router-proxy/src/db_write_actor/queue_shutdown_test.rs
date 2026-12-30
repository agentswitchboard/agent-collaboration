use super::*;
use router_clock::{ManualClock, RuntimeClock};
use std::time::Duration;
#[tokio::test]
async fn enqueue_after_shutdown_returns_closed_degraded() {
    let repository = Arc::new(BlockingDbWriteRepository::default());
    let actor = DbWriteActor::start(repository, 1);
    actor.shutdown().await;

    let enqueue_result = actor.try_enqueue(DbWriteCommand::provider_quota_exhausted(
        account_id("acct_closed"),
        RouteBand::Responses,
        ProviderErrorClassification::AccountQuotaExhausted,
        1_000,
    ));

    assert_eq!(enqueue_result, DbWriteEnqueueResult::ClosedDegraded);
}

#[tokio::test]
async fn shutdown_cancels_blocked_repository_write_within_threshold() {
    let repository = Arc::new(BlockingDbWriteRepository::default());
    let actor = DbWriteActor::start(repository.clone(), 1);

    let enqueue_result = actor.try_enqueue(DbWriteCommand::provider_quota_exhausted(
        account_id("acct_shutdown_blocked"),
        RouteBand::Responses,
        ProviderErrorClassification::AccountQuotaExhausted,
        1_000,
    ));
    assert_eq!(enqueue_result, DbWriteEnqueueResult::Enqueued);
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        repository.entered.notified(),
    )
    .await
    .unwrap_or_else(|_elapsed| panic!("actor should enter blocking repository write"));

    let clock = ManualClock::new(Default::default());
    let advance = async {
        clock
            .not_due_check_now(clock.monotonic_now().after(Duration::from_millis(250)))
            .await;
        clock.advance(Duration::from_millis(250)).unwrap();
    };
    tokio::time::timeout(Duration::from_millis(300), async {
        tokio::join!(
            actor.drain(250, async |grace, task| router_clock::timeout(
                &clock, grace, task
            )
            .await
            .is_ok()),
            advance
        );
    })
    .await
    .unwrap_or_else(|_elapsed| {
        panic!("db write actor shutdown must cancel blocked repository writes")
    });

    let enqueue_after_shutdown = actor.try_enqueue(DbWriteCommand::provider_quota_exhausted(
        account_id("acct_after_shutdown"),
        RouteBand::Responses,
        ProviderErrorClassification::AccountQuotaExhausted,
        1_001,
    ));
    assert_eq!(enqueue_after_shutdown, DbWriteEnqueueResult::ClosedDegraded);
}

#[tokio::test]
async fn shutdown_drains_finite_provider_quota_write_before_closing() {
    let clock = Arc::new(ManualClock::new(Default::default()));
    let repository = Arc::new(SlowRecordingDbWriteRepository::new(
        clock.clone(),
        Duration::from_millis(400),
    ));
    let actor = DbWriteActor::start(repository.clone(), 1);
    let account_id = account_id("acct_shutdown_drain");

    let enqueue_result = actor.try_enqueue(DbWriteCommand::provider_quota_exhausted(
        account_id.clone(),
        RouteBand::Responses,
        ProviderErrorClassification::AccountQuotaExhausted,
        1_000,
    ));
    assert_eq!(enqueue_result, DbWriteEnqueueResult::Enqueued);

    let advance = async {
        let now = clock.monotonic_now();
        clock
            .not_due_check_now(now.after(Duration::from_millis(400)))
            .await;
        clock.advance(Duration::from_millis(300)).unwrap();
        tokio::task::yield_now().await;
        assert!(repository.records().is_empty());
        clock.advance(Duration::from_millis(100)).unwrap();
    };
    tokio::join!(
        actor.drain(
            super::super::DB_WRITE_SHUTDOWN_DRAIN_GRACE_MS,
            async |grace, task| router_clock::timeout(clock.as_ref(), grace, task)
                .await
                .is_ok()
        ),
        advance
    );

    assert_eq!(
        repository.records(),
        vec![RecordedDbWrite::ProviderQuotaExhausted {
            account_id,
            route_band: RouteBand::Responses,
            classification: ProviderErrorClassification::AccountQuotaExhausted,
            observed_unix_seconds: 1_000,
        }]
    );
}

#[tokio::test]
async fn shutdown_with_empty_quota_queue_drains_affinity_before_active_mirror() {
    let repository = Arc::new(RecordingDbWriteRepository::default());
    let actor = DbWriteActor::start(repository.clone(), 1);
    let owner = PreviousResponseAffinityOwnerRecord::new(
        AffinityKeyHash::new("a".repeat(64)).unwrap(),
        account_id("acct_affinity_actor"),
        7,
        RouteBand::Responses,
        AffinitySourceTransport::HttpSse,
        1_000,
    );
    let reservation = ReservationId::new("reservation_shutdown");
    assert_eq!(
        actor.try_enqueue(DbWriteCommand::active_client_released(
            RouteBand::Responses,
            "runtime".into(),
            reservation.clone(),
            1_100,
        )),
        DbWriteEnqueueResult::Enqueued
    );
    assert_eq!(
        actor.try_enqueue(DbWriteCommand::previous_response_affinity_owner(
            owner.clone()
        )),
        DbWriteEnqueueResult::Enqueued
    );
    actor.shutdown().await;
    assert_eq!(
        repository.records(),
        [
            RecordedDbWrite::PreviousResponseAffinityOwner(owner),
            RecordedDbWrite::ActiveClientReleased {
                route_band: RouteBand::Responses,
                process_run_id: "runtime".into(),
                reservation_id: reservation,
                released_unix_seconds: 1_100,
            },
        ]
    );
}
