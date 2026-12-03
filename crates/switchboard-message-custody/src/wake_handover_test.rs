#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use std::{
    future::{Future, ready},
    pin::{Pin, pin},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use router_clock::{ClockInstant, ManualClock};
use runtime_primitives::{Clock, SyncTime};
use switchboard_machine_core_store::{
    InboxDecision, InboxOfferExpiry, InboxStore, MachineLocalStore,
};
use tokio::sync::{Mutex, mpsc};
use workspace_model::central_mail::{MessageBody, MessageRecord};

use super::*;
use crate::{
    custody_run_group::CustodyStop, recipient_inbox::RecipientInbox,
    recipient_sessions::UnavailableSessionInventory,
};

struct NeverOffer(AtomicUsize);

impl WakeDeliveryPort for NeverOffer {
    fn deliver_wake(&self, _: WakeDeliveryRequest) -> WakeDeliveryFuture<'_> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Box::pin(ready(Ok(WakeHandoverOutcome::Deferred)))
    }
}

#[derive(Clone, Copy)]
enum InterruptClaim {
    Deadline,
    FirstShareDeadline,
    StopWhileClaiming,
    StopBeforePort,
}

struct ClaimClock {
    clock: Arc<ManualClock>,
    utc_reads: AtomicUsize,
    interrupt: InterruptClaim,
    stop: CustodyStop,
}

impl Clock for ClaimClock {
    fn now(&self) -> SyncTime {
        self.clock.now()
    }
}

impl RuntimeClock for ClaimClock {
    fn utc_now(&self) -> Timestamp {
        // The first sample mints the claim ID. The second timestamps its SQLite write.
        if self.utc_reads.fetch_add(1, Ordering::Relaxed) == 1 {
            match self.interrupt {
                InterruptClaim::Deadline | InterruptClaim::FirstShareDeadline => {
                    let seconds = if matches!(self.interrupt, InterruptClaim::Deadline) {
                        61
                    } else {
                        31
                    };
                    let moved = self.clock.advance(Duration::from_secs(seconds));
                    assert!(moved.is_ok(), "{moved:?}");
                }
                InterruptClaim::StopWhileClaiming => self.stop.request(),
                InterruptClaim::StopBeforePort => {}
            }
        }
        self.clock.utc_now()
    }

    fn monotonic_now(&self) -> ClockInstant {
        self.clock.monotonic_now()
    }

    fn sleep_until(&self, deadline: ClockInstant) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        // The select constructs this timer after it checks the committed claim.
        if matches!(self.interrupt, InterruptClaim::StopBeforePort) {
            self.stop.request();
        }
        self.clock.sleep_until(deadline)
    }
}

#[tokio::test]
async fn an_elapsed_mark_during_claim_commit_reopens_the_wake_without_calling_the_port() {
    assert_unstarted_claim_reopens(InterruptClaim::Deadline).await;
}

#[tokio::test]
async fn graceful_stop_during_claim_commit_reopens_the_wake_without_calling_the_port() {
    assert_unstarted_claim_reopens(InterruptClaim::StopWhileClaiming).await;
}

#[tokio::test]
async fn graceful_stop_before_the_port_is_polled_reopens_the_wake() {
    assert_unstarted_claim_reopens(InterruptClaim::StopBeforePort).await;
}

struct ObserveOffer(mpsc::UnboundedSender<MessageId>);

impl WakeDeliveryPort for ObserveOffer {
    fn deliver_wake(&self, request: WakeDeliveryRequest) -> WakeDeliveryFuture<'_> {
        assert!(self.0.send(request.message_id).is_ok());
        Box::pin(ready(Ok(WakeHandoverOutcome::Deferred)))
    }
}

#[tokio::test]
async fn graceful_stop_retries_the_reopen_and_the_restarted_runner_offers_the_wake() {
    let ClaimFixture {
        root,
        clock,
        inbox,
        record,
    } = ClaimFixture::new().await;
    let stop = CustodyStop::new();
    let claim_clock = Arc::new(ClaimClock {
        clock: clock.clone(),
        utc_reads: AtomicUsize::new(0),
        interrupt: InterruptClaim::StopWhileClaiming,
        stop: stop.clone(),
    });
    let mut runner = WakeHandoverRunner::new(None, inbox.clone(), claim_clock, stop.0.subscribe());
    runner.reopen_failure = Some(sqlite_write_failure(root.path()).await);
    let offer = NeverOffer(AtomicUsize::new(0));
    let (reported, mut errors) = mpsc::unbounded_channel();
    let mut report = |error| assert!(reported.send(error).is_ok());
    {
        let mut pass = pin!(runner.visit_mark(&offer, next_mark_after(clock.now()), &mut report));
        let backoff = clock.monotonic_now().after(REOPEN_RETRY_BACKOFF);
        tokio::select! {
            () = clock.not_due_check_now(backoff) => {}
            _ = &mut pass => panic!("handover stopped before retrying the reopen"),
        }
        assert!(matches!(
            errors.try_recv().unwrap(),
            InboxCustodyError::Store(InboxStoreError::Database(_))
        ));
        let scan = inbox.lock().await.store.scan_wake_handoffs().await.unwrap();
        assert!(
            scan.healthy
                .iter()
                .any(|row| row.message_id == record.message_id
                    && matches!(row.handoff, WakeHandoff::Writing { .. }))
        );
        clock.advance(REOPEN_RETRY_BACKOFF).unwrap();
        assert!(!pass.await);
        assert!(errors.try_recv().is_err());
    }
    assert_eq!(offer.0.load(Ordering::Relaxed), 0);
    drop(runner);
    drop(inbox);

    assert_restart_offers(root.path(), clock, record).await;
}

#[tokio::test]
async fn graceful_stop_drains_a_reopen_queued_before_the_next_mark() {
    let ClaimFixture {
        root,
        clock,
        inbox,
        record,
    } = ClaimFixture::new().await;
    let mut later = record.clone();
    later.message_id = "019f0000-0000-7000-8000-000000000014".parse().unwrap();
    inbox
        .lock()
        .await
        .store
        .record_delivery(
            &later,
            InboxDecision::Accepted,
            clock.now().unix_millis() + 1,
            InboxOfferExpiry::SystemWithoutExpiry,
        )
        .await
        .unwrap();

    let stop = CustodyStop::new();
    let claim_clock = Arc::new(ClaimClock {
        clock: clock.clone(),
        utc_reads: AtomicUsize::new(0),
        interrupt: InterruptClaim::FirstShareDeadline,
        stop: stop.clone(),
    });
    let offer = Arc::new(NeverOffer(AtomicUsize::new(0)));
    let mut runner = WakeHandoverRunner::new(
        Some(offer.clone()),
        inbox.clone(),
        claim_clock,
        stop.0.subscribe(),
    );
    runner.reopen_failure = Some(sqlite_write_failure(root.path()).await);

    let first_mark = next_mark_after(clock.now());
    let next_mark = next_mark_after(first_mark);
    let mut failures = Vec::new();
    {
        let mut run = pin!(runner.run(|error| {
            // settle queues the failed reopen before it reports the error.
            failures.push(error);
            stop.request();
        }));
        tokio::select! {
            () = clock.not_due_check_now(clock.wall_deadline(first_mark)) => {}
            () = &mut run => panic!("handover stopped before the first mark"),
        }
        clock.advance_to(first_mark).unwrap();
        run.await;
    }
    assert!(clock.now() < next_mark);
    assert!(matches!(
        failures.as_slice(),
        [InboxCustodyError::Store(InboxStoreError::Database(_))]
    ));
    assert_eq!(offer.0.load(Ordering::Relaxed), 0);
    drop(inbox);
    assert_restart_offers(root.path(), clock, record).await;
}

#[expect(clippy::panic, reason = "The fixture requires an actual SQLite error.")]
async fn sqlite_write_failure(root: &std::path::Path) -> InboxStoreError {
    use switchboard_machine_core_store::MachineLocalStoreError;

    let unavailable = root.join("missing-directory").join("machine.sqlite");
    let Err(MachineLocalStoreError::Database(error)) = MachineLocalStore::open(&unavailable).await
    else {
        panic!("expected SQLite to reject a missing parent directory");
    };
    error.into()
}

#[expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "The restart witness must fail at the broken boundary."
)]
async fn assert_restart_offers(
    root: &std::path::Path,
    clock: Arc<ManualClock>,
    record: MessageRecord,
) {
    let store = InboxStore::new(
        MachineLocalStore::open(&root.join("machine.sqlite"))
            .await
            .unwrap(),
    );
    let reopened = test_inbox(store, record.target.machine_id.clone(), clock.clone());
    let scan = reopened
        .lock()
        .await
        .store
        .scan_wake_handoffs()
        .await
        .unwrap();
    assert!(
        scan.healthy
            .iter()
            .any(|row| row.message_id == record.message_id && row.handoff == WakeHandoff::Waiting)
    );
    let restart_stop = CustodyStop::new();
    let (observed, mut offered) = mpsc::unbounded_channel();
    let restarted = WakeHandoverRunner::new(
        Some(Arc::new(ObserveOffer(observed))),
        reopened,
        clock.clone(),
        restart_stop.0.subscribe(),
    );
    let mut run = pin!(restarted.run(|error| panic!("restarted handover failed: {error}")));
    let mark = next_mark_after(clock.now());
    tokio::select! {
        () = clock.not_due_check_now(clock.wall_deadline(mark)) => {}
        () = &mut run => panic!("handover stopped before its first mark"),
    }
    clock.advance_to(mark).unwrap();
    tokio::select! {
        request = offered.recv() => assert_eq!(request, Some(record.message_id)),
        () = &mut run => panic!("handover stopped before offering the wake"),
    }
    restart_stop.request();
    run.await;
}

#[expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "Fixture failures identify the broken handover step."
)]
async fn assert_unstarted_claim_reopens(interrupt: InterruptClaim) {
    let fixture = ClaimFixture::new().await;
    let (clock, inbox) = (&fixture.clock, &fixture.inbox);
    let stop = CustodyStop::new();
    let mark_end = next_mark_after(clock.now());
    let claim_clock = Arc::new(ClaimClock {
        clock: clock.clone(),
        utc_reads: AtomicUsize::new(0),
        interrupt,
        stop: stop.clone(),
    });
    let mut runner =
        WakeHandoverRunner::new(None, inbox.clone(), claim_clock.clone(), stop.0.subscribe());
    let offer = NeverOffer(AtomicUsize::new(0));
    let mut errors = Vec::new();
    let mut report = |error| errors.push(error);
    let continuing = runner.visit_mark(&offer, mark_end, &mut report).await;
    let deadline_elapsed = matches!(interrupt, InterruptClaim::Deadline);
    assert_eq!(continuing, deadline_elapsed);

    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(clock.now() > mark_end, deadline_elapsed);
    // Minting, claiming and restoring all sampled the clock.
    assert_eq!(claim_clock.utc_reads.load(Ordering::Relaxed), 3);
    assert_eq!(offer.0.load(Ordering::Relaxed), 0);
    let scan = inbox.lock().await.store.scan_wake_handoffs().await.unwrap();
    assert!(scan.corrupt_rows.is_empty());
    let [row] = scan.healthy.as_slice() else {
        panic!("expected the kept wake")
    };
    assert_eq!(row.message_id, fixture.record.message_id);
    assert_eq!(row.handoff, WakeHandoff::Waiting);
}

struct ClaimFixture {
    root: tempfile::TempDir,
    clock: Arc<ManualClock>,
    inbox: SharedRecipientInbox,
    record: MessageRecord,
}

impl ClaimFixture {
    #[expect(
        clippy::unwrap_used,
        reason = "Fixture identities and SQLite setup must succeed."
    )]
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let clock = Arc::new(
            ManualClock::starting_at(SyncTime::from_unix_millis(1_763_380_800_000)).unwrap(),
        );
        let target = SessionRef {
            machine_id: "019f0000-0000-7000-8000-000000000011".parse().unwrap(),
            session_id: "target".parse().unwrap(),
        };
        let record = MessageRecord::queued_central(
            "019f0000-0000-7000-8000-000000000012".parse().unwrap(),
            target.clone(),
            MessageBody::Wake {
                wake_id: "019f0000-0000-7000-8000-000000000013".parse().unwrap(),
                text: PostText::try_from("read the result".to_owned()).unwrap(),
                delivery: Some(MessageDelivery::Auto),
                generation_guard: None,
            },
            clock.utc_now(),
        );
        let mut store = InboxStore::new(
            MachineLocalStore::open(&root.path().join("machine.sqlite"))
                .await
                .unwrap(),
        );
        store
            .record_delivery(
                &record,
                InboxDecision::Accepted,
                clock.now().unix_millis(),
                InboxOfferExpiry::SystemWithoutExpiry,
            )
            .await
            .unwrap();
        let inbox = test_inbox(store, target.machine_id, clock.clone());
        Self {
            root,
            clock,
            inbox,
            record,
        }
    }
}

fn test_inbox(
    store: InboxStore,
    machine_id: workspace_ids::MachineId,
    clock: Arc<ManualClock>,
) -> SharedRecipientInbox {
    let directory = crate::recipient_sessions::CombinedRecipientSessionDirectory::new(
        crate::recipient_sessions::RecipientSessionSources {
            codex: Arc::new(UnavailableSessionInventory),
            managed_providers: Arc::new(UnavailableSessionInventory),
            claude_terminal: Arc::new(UnavailableSessionInventory),
            antigravity_cli: Arc::new(UnavailableSessionInventory),
        },
    );
    Arc::new(Mutex::new(RecipientInbox::new(
        store,
        machine_id,
        Arc::new(directory),
        clock,
    )))
}
