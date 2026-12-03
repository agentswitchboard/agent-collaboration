#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use std::{
    collections::BTreeSet,
    future::Future,
    os::unix::fs::DirBuilderExt as _,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use central_link_protocol::schedule_rpc::StartScheduleRun;
use router_clock::{ManualClock, RuntimeClock};
use switchboard_central_link::link_policy::LinkStatus;
use switchboard_coordination_ports::{message_tools::SessionId, schedule_tools::Timestamp};
use switchboard_link_lease::DiscoverySource;
use switchboard_machine_core_store::{
    MACHINE_LOCAL_DATABASE, ScheduleAttemptStore, load_or_create_machine_id,
};
use switchboard_machine_enrollment::{
    DiscoveryAnswer, EnrollmentId, OrganizationId, RefreshAnswer, RefreshCredential, RefreshOwner,
    RefreshSource, SignInFailure,
};
use switchboard_machine_enrollment_store::test_support::{
    open_fixture_store, write_fixture_enrollment,
};
use switchboard_message_custody::{
    custody_task::{CustodyEventSink, CustodyTaskEvent},
    recipient_sessions::{RecipientSessionAnswer, RecipientSessionDirectory},
};
use tokio::sync::{oneshot, watch};

use super::{
    MessageUnit, SCHEDULE_SHUTDOWN_BUDGET, UnitBuildInputs, UnitLinkInputs, run_link_and_schedule,
    spawn_driver_task,
};
use crate::{
    CentralWorkPort, State,
    central_work_port::WorkCallContext,
    schedule_run_port::{ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter},
};

struct NoopDiscovery;
impl DiscoverySource for NoopDiscovery {
    async fn discover(&self) -> Result<DiscoveryAnswer, SignInFailure> {
        std::future::pending().await
    }
}

struct NoopRefresh;
impl RefreshSource for NoopRefresh {
    async fn refresh(&self, _: &RefreshCredential) -> RefreshAnswer {
        std::future::pending().await
    }
}

struct EmptyRecipients;
impl RecipientSessionDirectory for EmptyRecipients {
    fn query_recipient_session<'lookup>(
        &'lookup self,
        _session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'lookup>> {
        Box::pin(std::future::ready(RecipientSessionAnswer::UnknownSession))
    }
}

struct DiscardCustodyEvents;
impl CustodyEventSink for DiscardCustodyEvents {
    fn record_event(&self, _event: CustodyTaskEvent) {}
}

struct NoopScheduleExecutor;
impl ScheduleRunExecutionPort for NoopScheduleExecutor {
    fn execute<'run>(
        &'run self,
        _start: StartScheduleRun,
        _reporter: &'run dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'run> {
        Box::pin(std::future::ready(()))
    }
}

fn is_ready<F: Future + Unpin>(future: &mut F) -> bool {
    let waker = futures_util::task::noop_waker();
    let mut cx = Context::from_waker(&waker);
    matches!(Pin::new(future).poll(&mut cx), Poll::Ready(_))
}

#[tokio::test]
async fn run_link_and_schedule_joins_schedule_flush_after_link_exits_first() {
    let clock = Arc::new(ManualClock::new("2030-01-01T12:00:00Z".parse().unwrap()));
    let (link_done_tx, link_done_rx) = oneshot::channel();
    let (release_flush, wait_flush) = oneshot::channel();
    let (flushed_tx, flushed_rx) = oneshot::channel();

    let mut joined = tokio::spawn({
        let clock = Arc::clone(&clock);
        async move {
            run_link_and_schedule(
                async move {
                    let _ = link_done_tx.send(());
                },
                async move {
                    let _ = wait_flush.await;
                    let _ = flushed_tx.send(());
                },
                clock.as_ref(),
            )
            .await;
        }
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
async fn run_link_and_schedule_bounds_stalled_schedule_shutdown() {
    let clock = Arc::new(ManualClock::new("2030-01-01T12:00:00Z".parse().unwrap()));
    let (link_done_tx, link_done_rx) = oneshot::channel();
    let mut joined = tokio::spawn({
        let clock = Arc::clone(&clock);
        async move {
            run_link_and_schedule(
                async move {
                    let _ = link_done_tx.send(());
                },
                std::future::pending::<()>(),
                clock.as_ref(),
            )
            .await;
        }
    });

    link_done_rx.await.unwrap();
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
    assert!(!is_ready(&mut joined));

    clock.advance(SCHEDULE_SHUTDOWN_BUDGET).unwrap();
    joined.await.unwrap();
}

#[tokio::test]
async fn message_unit_driver_joins_schedule_loop_after_link_driver_returns_first() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("mac");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let now: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
    let clock = Arc::new(ManualClock::new(now));
    let organization_id: OrganizationId = "019a0000-0000-7000-8000-000000000001".parse().unwrap();
    let machine_id = load_or_create_machine_id(&root, clock.utc_now().timestamp_millis())
        .await
        .unwrap();
    let enrollment_id: EnrollmentId = "019a0000-0000-7000-8000-000000000003".parse().unwrap();

    let store = open_fixture_store(&root, machine_id.clone(), clock.clone()).await;
    let context =
        write_fixture_enrollment(&store, machine_id.clone(), organization_id, enrollment_id).await;

    let (link_exited_tx, link_exited_rx) = oneshot::channel();
    let link_exited_tx = Arc::new(tokio::sync::Mutex::new(Some(link_exited_tx)));
    let (link_status, link_status_rx) = watch::channel(LinkStatus::NotEnrolled);
    let (_work_ctx_tx, work_ctx_rx) = watch::channel(WorkCallContext {
        supervisor: State::Closed,
        lane: None,
        stored_ending: None,
        ended_enrollment: None,
    });
    let central_work = CentralWorkPort::new(work_ctx_rx, link_status_rx);
    let refresh_owner =
        RefreshOwner::new(store.clone(), NoopRefresh, clock.clone(), context.clone());
    let unit = MessageUnit::assemble(
        UnitBuildInputs {
            root: root.clone(),
            store: store.clone(),
            context,
            excluded: BTreeSet::new(),
            clock: clock.clone(),
            recipients: Arc::new(EmptyRecipients),
            custody_events: Arc::new(DiscardCustodyEvents),
            notice_port: None,
            wake_delivery: None,
            schedule_executor: Some((Arc::new(NoopScheduleExecutor), central_work)),
            link_status,
        },
        UnitLinkInputs {
            discovery: NoopDiscovery,
            refresh_owner,
            run_driver: move |mut driver: super::EnrollmentLinkDriver| {
                let link_exited_tx = Arc::clone(&link_exited_tx);
                async move {
                    let _ = driver.shutdown.wait_for(|stopped| *stopped).await;
                    if let Some(tx) = link_exited_tx.lock().await.take() {
                        let _ = tx.send(());
                    }
                }
            },
        },
    )
    .await
    .unwrap();

    // Stop the driver: link_run returns immediately and MessageUnit joins the schedule loop cleanly.
    unit.driver.stop.send_replace(true);
    link_exited_rx.await.unwrap();
    unit.driver.joined.clone().await;

    unit.settings.stop.send_replace(true);
    unit.settings.joined.await;
    store.request_close();
    let _ = store.join().await;

    let mut attempts = ScheduleAttemptStore::open(&root.join(MACHINE_LOCAL_DATABASE))
        .await
        .unwrap();
    assert!(
        attempts
            .unacknowledged(10, None)
            .await
            .unwrap()
            .items
            .is_empty()
    );
}

#[tokio::test]
async fn owned_link_task_joins_schedule_flush_after_link_returns_first() {
    let clock = Arc::new(ManualClock::new("2030-01-01T12:00:00Z".parse().unwrap()));
    let (driver_stop, mut link_shutdown) = watch::channel(false);
    let mut schedule_shutdown = link_shutdown.clone();
    let (link_exited_tx, link_exited_rx) = oneshot::channel();
    let (release_flush, wait_flush) = oneshot::channel();
    let (flushed_tx, flushed_rx) = oneshot::channel();

    let task = spawn_driver_task(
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
        clock,
    );

    task.stop.send_replace(true);
    link_exited_rx.await.unwrap();
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
    let mut joined = task.joined.clone();
    assert!(
        !is_ready(&mut joined),
        "OwnedLinkTask must not cancel schedule shutdown flush when link_run exits first"
    );

    release_flush.send(()).unwrap();
    joined.await;
    assert!(flushed_rx.await.is_ok());
}
