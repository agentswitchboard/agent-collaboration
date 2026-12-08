//! A keep-warm row's times never run backward, and a stale replacement never lands.
use super::*;
use central_engine_model::MAX_ALARM_UNIX_MILLIS;
use hegel::generators as gs;

const MACHINE_SCOPE: KeepWarmScopeKind = KeepWarmScopeKind::Machine;

async fn stored(connection: &mut SqliteConnection) -> Option<KeepWarmOverride> {
    let mut tx = lent(connection);
    KeepWarmRepository { tx: &mut tx }
        .find(KeepWarmKey {
            scope: &subject(HarnessKind::Claude).scope(MACHINE_SCOPE),
            harness: &HarnessKind::Claude,
            model: None,
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn a_replacement_from_a_stale_read_fails_even_within_the_same_millisecond() {
    let mut connection = store().await;
    let mut ids = Ids(0);
    let scope = subject(HarnessKind::Claude).scope(MACHINE_SCOPE);
    set(
        &mut connection,
        &mut ids,
        scope.clone(),
        HarnessKind::Claude,
        warm(30, 2),
        0,
    )
    .await;
    let stale = stored(&mut connection).await.unwrap();
    let current = set(
        &mut connection,
        &mut ids,
        scope,
        HarnessKind::Claude,
        KeepWarmPolicy::Disabled,
        0,
    )
    .await;
    assert_eq!(
        current.updated_at, stale.updated_at,
        "the clock did not move"
    );

    let mut tx = lent(&mut connection);
    let late = KeepWarmRepository { tx: &mut tx }
        .replace_policy(&stale, warm(10, 1), at(0))
        .await;

    assert_eq!(late, Err(StoreFailure::Unavailable));
    assert_eq!(stored(&mut connection).await, Some(current));
}

#[hegel::test(test_cases = 60)]
fn clock_steps_back_never_move_a_rows_times_backward(case: hegel::TestCase) {
    // Arrange: a run of clock readings that may step back and forth.
    let readings = case.draw(
        gs::vecs(gs::integers::<i64>().min_value(-3_600).max_value(3_600))
            .min_size(1)
            .max_size(8),
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut connection = store().await;
        let mut ids = Ids(0);
        let scope = subject(HarnessKind::Claude).scope(MACHINE_SCOPE);
        let mut latest = None;
        for (index, seconds) in readings.iter().copied().enumerate() {
            let policy = if index % 2 == 0 {
                warm(30, 2)
            } else {
                KeepWarmPolicy::Disabled
            };

            // Act
            let written = set(
                &mut connection,
                &mut ids,
                scope.clone(),
                HarnessKind::Claude,
                policy,
                seconds,
            )
            .await;

            // Assert: created once, updated at the latest reading so far, and
            // the stored row decodes to what the service returned.
            latest = Some(latest.map_or(at(seconds), |prior: EngineTime| prior.max(at(seconds))));
            assert_eq!(written.created_at, at(readings[0]));
            assert_eq!(Some(written.updated_at), latest);
            assert!(written.updated_at >= written.created_at);
            assert_eq!(stored(&mut connection).await, Some(written));
        }
    });
}

#[tokio::test]
async fn a_clock_outside_centrals_range_writes_nothing() {
    let mut connection = store().await;
    let mut tx = lent(&mut connection);
    let mut service = KeepWarmService::in_transaction(&mut tx);
    for millis in [MAX_ALARM_UNIX_MILLIS + 1, -MAX_ALARM_UNIX_MILLIS - 1] {
        let refused = service
            .set_override(
                KeepWarmChange {
                    scope: subject(HarnessKind::Claude).scope(MACHINE_SCOPE),
                    harness: HarnessKind::Claude,
                    model: None,
                    policy: KeepWarmPolicy::Disabled,
                },
                &mut Context {
                    now: EngineTime::from_timestamp_millis(millis).unwrap(),
                    ids: &mut Ids(0),
                },
            )
            .await;
        assert_eq!(refused, Err(KeepWarmServiceError::TimeOutOfRange));
    }
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM keep_warm_overrides")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(rows, 0);
}
