use super::*;
use std::sync::Arc;

fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new("2001-01-01T00:00:00Z".parse().unwrap()))
}

#[test]
fn a_wall_deadline_keeps_its_elapsed_point_until_expiry() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async {
        let clock = clock();
        let runtime_clock: &dyn RuntimeClock = clock.as_ref();
        let wall_due = SyncTime::from_unix_millis(978_307_210_000);
        let elapsed_due = ClockInstant::ZERO.after(Duration::from_secs(10));
        assert_eq!(runtime_clock.wall_deadline(wall_due), elapsed_due);

        for step in [5, 4] {
            clock.advance(Duration::from_secs(step)).unwrap();
            assert_eq!(runtime_clock.wall_deadline(wall_due), elapsed_due);
        }
        let sleeping = tokio::spawn({
            let clock = clock.clone();
            let deadline = runtime_clock.wall_deadline(wall_due);
            async move { clock.sleep_until(deadline).await }
        });
        clock.not_due_check_now(elapsed_due).await;
        assert!(!sleeping.is_finished());

        clock.advance(Duration::from_secs(1)).unwrap();
        sleeping.await.unwrap();
        assert_eq!(runtime_clock.wall_deadline(wall_due), elapsed_due);
        clock.advance(Duration::from_secs(1)).unwrap();
        assert_eq!(
            runtime_clock.wall_deadline(wall_due),
            ClockInstant::ZERO.after(Duration::from_secs(11))
        );
    });
}

#[test]
fn one_advance_moves_both_readings_and_wakes_all_due_sleepers_without_native_time() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async {
        let clock = clock();
        let due = ClockInstant::ZERO.after(Duration::from_secs(10));
        let mut tasks = Vec::new();
        for _ in 0..2 {
            let clock = clock.clone();
            tasks.push(tokio::spawn(async move { clock.sleep_until(due).await }));
        }
        clock.not_due_check_now(due).await;

        clock.advance(Duration::from_secs(9)).unwrap();
        clock.not_due_check_now(due).await;
        assert!(tasks.iter().all(|task| !task.is_finished()));
        clock.advance(Duration::from_secs(1)).unwrap();
        for task in tasks {
            task.await.unwrap();
        }

        assert_eq!(
            clock.utc_now(),
            "2001-01-01T00:00:10Z".parse::<DateTime<Utc>>().unwrap()
        );
        assert_eq!(clock.now().unix_millis(), 978_307_210_000);
        assert_eq!(clock.monotonic_now(), due);
    });
}

#[test]
fn a_cancelled_sleep_does_not_hold_a_later_advance() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async {
        let clock = clock();
        let due = ClockInstant::ZERO.after(Duration::from_secs(1));
        let task = tokio::spawn({
            let clock = clock.clone();
            async move { clock.sleep_until(due).await }
        });
        clock.not_due_check_now(due).await;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());

        clock.advance(Duration::from_secs(1)).unwrap();
        clock.sleep_until(due).await;

        assert_eq!(
            clock.utc_now(),
            "2001-01-01T00:00:01Z".parse::<DateTime<Utc>>().unwrap()
        );
    });
}

#[test]
fn an_operation_times_out_only_after_the_same_manual_clock_reaches_its_deadline() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async {
        let clock = clock();
        let deadline = ClockInstant::ZERO.after(Duration::from_secs(10));
        let task = tokio::spawn({
            let clock = clock.clone();
            async move {
                crate::timeout(
                    &*clock,
                    Duration::from_secs(10),
                    std::future::pending::<()>(),
                )
                .await
            }
        });
        clock.not_due_check_now(deadline).await;

        clock.advance(Duration::from_secs(9)).unwrap();
        clock.not_due_check_now(deadline).await;
        assert!(!task.is_finished());
        clock.advance(Duration::from_secs(1)).unwrap();

        assert!(task.await.unwrap().is_err());
        assert_eq!(
            clock.utc_now(),
            "2001-01-01T00:00:10Z".parse::<DateTime<Utc>>().unwrap()
        );
    });
}

#[test]
fn an_operation_already_ready_at_the_deadline_keeps_its_result() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async {
        let clock = clock();
        let result = crate::timeout_at(&*clock, ClockInstant::ZERO, std::future::ready(42)).await;
        assert_eq!(result.unwrap(), 42);
        assert_eq!(clock.monotonic_now(), ClockInstant::ZERO);
    });
}

#[test]
fn the_timeout_budget_starts_when_created_even_if_polling_is_delayed() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async {
        let clock = clock();
        let waiting = crate::timeout(
            &*clock,
            Duration::from_secs(10),
            std::future::pending::<()>(),
        );
        clock.advance(Duration::from_secs(10)).unwrap();
        assert!(waiting.await.is_err());
        assert_eq!(
            clock.monotonic_now(),
            ClockInstant::ZERO.after(Duration::from_secs(10))
        );
    });
}

#[test]
fn correcting_utc_preserves_the_existing_elapsed_deadline() {
    let clock = clock();
    clock.advance(Duration::from_secs(10)).unwrap();
    let elapsed = clock.monotonic_now();
    clock.set_utc("2000-12-31T23:59:00Z".parse().unwrap());
    assert_eq!(clock.monotonic_now(), elapsed);
    assert_eq!(clock.now().unix_millis(), 978_307_140_000);
    clock.advance(Duration::from_secs(5)).unwrap();
    assert_eq!(clock.monotonic_now(), elapsed.after(Duration::from_secs(5)));
    assert_eq!(
        clock.utc_now(),
        "2000-12-31T23:59:05Z".parse::<DateTime<Utc>>().unwrap()
    );
}

#[test]
fn equal_deadlines_get_distinct_monotonic_registration_ids() {
    let clock = clock();
    let deadline = ClockInstant::ZERO.after(Duration::from_secs(5));
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    let mut first = clock.sleep_until(deadline);
    assert!(first.as_mut().poll(&mut context).is_pending());
    let checkpoint = clock.wait_checkpoint();
    let mut second = clock.sleep_until(deadline);
    assert!(second.as_mut().poll(&mut context).is_pending());

    let repeated = clock.wait_registrations_since(checkpoint);
    assert_eq!(
        repeated.as_slice(),
        &[WaitRegistration {
            id: checkpoint,
            deadline,
            first_polled_at: Some(ClockInstant::ZERO),
            dropped: false,
        }]
    );
    assert_eq!(clock.wait_registrations_since(0).len(), 2);
    assert_eq!(clock.active_waits(), clock.wait_registrations_since(0));
    drop(first);
    assert_eq!(clock.active_waits(), repeated);
    drop(second);
    assert!(clock.active_waits().is_empty());
    assert_eq!(clock.wait_checkpoint(), 2);
}

#[test]
fn dropping_an_unpolled_wait_never_records_a_first_poll() {
    let clock = clock();
    let checkpoint = clock.wait_checkpoint();
    let deadline = ClockInstant::ZERO.after(Duration::from_secs(5));

    drop(clock.sleep_until(deadline));

    assert!(clock.active_waits().is_empty());
    assert_eq!(
        clock.wait_registrations_since(checkpoint).as_slice(),
        &[WaitRegistration {
            id: checkpoint,
            deadline,
            first_polled_at: None,
            dropped: true,
        }]
    );
}
