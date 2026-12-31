#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use router_clock::ManualClock;
use switchboard_coordination_ports::schedule_tools::Timestamp;
use tokio::sync::{mpsc, oneshot, watch};

use super::{run_link_and_schedule, spawn_driver_task};
use crate::{Event, Generation, StopReport, StopResult, stop_part::stop_driver_task};

fn is_ready<F: Future + Unpin>(future: &mut F) -> bool {
    let waker = futures_util::task::noop_waker();
    let mut cx = Context::from_waker(&waker);
    matches!(Pin::new(future).poll(&mut cx), Poll::Ready(_))
}

#[tokio::test]
async fn run_link_and_schedule_joins_schedule_flush_after_link_exits_first() {
    let (link_done_tx, link_done_rx) = oneshot::channel();
    let (release_flush, wait_flush) = oneshot::channel();
    let (flushed_tx, flushed_rx) = oneshot::channel();

    let mut joined = tokio::spawn(async move {
        run_link_and_schedule(
            async move {
                let _ = link_done_tx.send(());
            },
            async move {
                let _ = wait_flush.await;
                let _ = flushed_tx.send(());
            },
        )
        .await;
    });

    link_done_rx.await.unwrap();
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
    assert!(
        !is_ready(&mut joined),
        "link exiting first must not cancel the in-flight schedule flush"
    );

    release_flush.send(()).unwrap();
    joined.await.unwrap();
    assert!(flushed_rx.await.is_ok());
}

#[tokio::test]
async fn stop_part_uses_full_driver_budget_and_reports_timed_out_on_stalled_flush() {
    let now: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
    let clock = Arc::new(ManualClock::new(now));
    let generation = Generation(std::num::NonZeroU64::MIN);

    // Case 1: Schedule flush finishes at 3s (within the 5s driver stop budget) -> Joined.
    let (driver_stop, mut link_shutdown) = watch::channel(false);
    let mut schedule_shutdown = link_shutdown.clone();
    let (link_exited_tx, link_exited_rx) = oneshot::channel();
    let (release_flush, wait_flush) = oneshot::channel();
    let (flushed_tx, flushed_rx) = oneshot::channel();
    let driver = spawn_driver_task(
        driver_stop,
        || {},
        async move {
            let _ = link_shutdown.wait_for(|stopped| *stopped).await;
            let _ = link_exited_tx.send(());
        },
        Some(async move {
            let _ = schedule_shutdown.wait_for(|stopped| *stopped).await;
            let _ = wait_flush.await;
            let _ = flushed_tx.send(());
        }),
    );

    let (events_tx, mut events_rx) = mpsc::unbounded_channel();
    let mut stop_fut = tokio::spawn(stop_driver_task(
        generation,
        Duration::from_secs(5),
        &driver,
        clock.clone(),
        events_tx,
    ));
    link_exited_rx.await.unwrap();
    clock.advance(Duration::from_secs(3)).unwrap();
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
    assert!(
        !is_ready(&mut stop_fut),
        "flush must still have the remaining outer 5s driver budget after 3s"
    );
    release_flush.send(()).unwrap();
    stop_fut.await.unwrap();
    assert!(flushed_rx.await.is_ok());
    let Event::StopFinished(StopReport::Driver { result, .. }) = events_rx.recv().await.unwrap()
    else {
        panic!("expected StopFinished(Driver)");
    };
    assert_eq!(result, StopResult::Joined);

    // Case 2: Schedule flush stalls past the 5s driver stop budget -> TimedOut (never false Joined).
    let (driver_stop_2, mut link_shutdown_2) = watch::channel(false);
    let (link_exited_tx_2, link_exited_rx_2) = oneshot::channel();
    let driver_2 = spawn_driver_task(
        driver_stop_2,
        || {},
        async move {
            let _ = link_shutdown_2.wait_for(|stopped| *stopped).await;
            let _ = link_exited_tx_2.send(());
        },
        Some(std::future::pending::<()>()),
    );
    let (events_tx_2, mut events_rx_2) = mpsc::unbounded_channel();
    let stop_fut_2 = tokio::spawn(stop_driver_task(
        generation,
        Duration::from_secs(5),
        &driver_2,
        clock.clone(),
        events_tx_2,
    ));
    link_exited_rx_2.await.unwrap();
    clock.advance(Duration::from_secs(5)).unwrap();
    stop_fut_2.await.unwrap();
    let Event::StopFinished(StopReport::Driver {
        result: result_2, ..
    }) = events_rx_2.recv().await.unwrap()
    else {
        panic!("expected StopFinished(Driver)");
    };
    assert_eq!(result_2, StopResult::TimedOut);
}
#[tokio::test]
async fn owner_logs_the_panic_class_without_the_payload() {
    let events = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .without_time()
        .with_ansi(false)
        .with_writer(events.reopen().unwrap())
        .finish();
    let dispatch = tracing::Dispatch::new(subscriber);
    let _guard = tracing::dispatcher::set_default(&dispatch);
    let task = super::OwnedLinkTask::new(
        watch::channel(false).0,
        tokio::spawn(async { panic!("login-canary") }),
        || {},
    );
    task.joined.await;
    let observed = std::fs::read_to_string(events.path()).unwrap();
    assert!(
        observed.contains("ERROR")
            && observed.contains("reason=\"panic\"")
            && observed.contains("task_id="),
        "{observed}"
    );
    assert!(!observed.contains("login-canary"));
}
