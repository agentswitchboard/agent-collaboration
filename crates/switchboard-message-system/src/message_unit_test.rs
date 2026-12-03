#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use std::{
    collections::BTreeSet,
    future::Future,
    os::unix::fs::DirBuilderExt as _,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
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
use tokio::sync::{mpsc, oneshot, watch};

use super::{
    MessageUnit, UnitBuildInputs, UnitLinkInputs, run_link_and_schedule, spawn_driver_task,
};
use crate::{
    CentralWorkPort, Event, Generation, State, StopReport, StopResult, StopTarget, UnitPiece,
    central_work_port::WorkCallContext,
    schedule_run_port::{ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter},
    stop_part::stop_part,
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

async fn assemble_fixture_unit(
    root: &std::path::Path,
    clock: Arc<ManualClock>,
    run_driver: impl FnOnce(super::EnrollmentLinkDriver) -> Pin<Box<dyn Future<Output = ()> + Send>>
    + Send
    + 'static,
) -> (
    MessageUnit,
    switchboard_machine_enrollment_store::MachineEnrollmentStore,
) {
    let organization_id: OrganizationId = "019a0000-0000-7000-8000-000000000001".parse().unwrap();
    let machine_id = load_or_create_machine_id(root, clock.utc_now().timestamp_millis())
        .await
        .unwrap();
    let enrollment_id: EnrollmentId = "019a0000-0000-7000-8000-000000000003".parse().unwrap();
    let store = open_fixture_store(root, machine_id.clone(), clock.clone()).await;
    let context =
        write_fixture_enrollment(&store, machine_id, organization_id, enrollment_id).await;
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
            root: root.to_path_buf(),
            store: store.clone(),
            context,
            excluded: BTreeSet::new(),
            clock,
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
            run_driver,
        },
    )
    .await
    .unwrap();
    (unit, store)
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
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("mac");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let now: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
    let clock = Arc::new(ManualClock::new(now));
    let (mut unit, store) = assemble_fixture_unit(&root, clock.clone(), |mut driver| {
        Box::pin(async move {
            let _ = driver.shutdown.wait_for(|stopped| *stopped).await;
        })
    })
    .await;

    // Stop the assembled default driver cleanly before replacing it with a controlled driver task.
    unit.driver.stop.send_replace(true);
    unit.driver.joined.clone().await;

    // Case 1: Schedule flush finishes at 3s (within the 5s driver stop budget) -> Joined.
    let (driver_stop, mut link_shutdown) = watch::channel(false);
    let mut schedule_shutdown = link_shutdown.clone();
    let (link_exited_tx, link_exited_rx) = oneshot::channel();
    let (release_flush, wait_flush) = oneshot::channel();
    let (flushed_tx, flushed_rx) = oneshot::channel();
    unit.driver = spawn_driver_task(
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
    let target = StopTarget::Unit {
        generation: Generation(std::num::NonZeroU64::MIN),
        piece: UnitPiece::Driver,
    };
    let mut stop_fut = tokio::spawn(stop_part(
        target,
        Duration::from_secs(5),
        Some(&unit),
        None,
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
    unit.driver = spawn_driver_task(
        driver_stop_2,
        || {},
        async move {
            let _ = link_shutdown_2.wait_for(|stopped| *stopped).await;
            let _ = link_exited_tx_2.send(());
        },
        Some(std::future::pending::<()>()),
    );
    let (events_tx_2, mut events_rx_2) = mpsc::unbounded_channel();
    let stop_fut_2 = tokio::spawn(stop_part(
        target,
        Duration::from_secs(5),
        Some(&unit),
        None,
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
