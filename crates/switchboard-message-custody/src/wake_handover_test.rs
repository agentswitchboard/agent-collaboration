#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use router_clock::ClockNow as _;
use std::{
    future::{Future, ready},
    pin::{Pin, pin},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use router_clock::{ClockInstant, ManualClock};
use runtime_primitives::{Clock, SyncTime};
use switchboard_machine_core_store::{
    InboxDecision, InboxOfferExpiry, InboxStore, InboxStoreError, MachineLocalStore,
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

impl router_clock::ClockNow for ClaimClock {
    fn utc_now(&self) -> Timestamp {
        // The first sample mints the claim ID. The second timestamps its SQLite write.
        if self.utc_reads.fetch_add(1, Ordering::Relaxed) == 1
            && matches!(self.interrupt, InterruptClaim::StopWhileClaiming)
        {
            self.stop.request();
        }
        self.clock.utc_now()
    }

    fn monotonic_now(&self) -> ClockInstant {
        self.clock.monotonic_now()
    }
}

impl RuntimeClock for ClaimClock {
    fn sleep_until(&self, deadline: ClockInstant) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        self.clock.sleep_until(deadline)
    }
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
    let offer = Arc::new(NeverOffer(AtomicUsize::new(0)));
    let runner = WakeHandoverRunner::new(
        Some(offer.clone()),
        inbox.clone(),
        claim_clock,
        stop.0.subscribe(),
    );
    let err = sqlite_write_failure(root.path()).await;
    runner
        .faults
        .lock()
        .unwrap()
        .save_faults
        .push_back(SaveFault::ReopenOnly(err));
    let (reported, mut errors) = mpsc::unbounded_channel();
    let mark = next_mark_after(clock.now());
    {
        let mut run = pin!(runner.run(|error| assert!(reported.send(error).is_ok())));
        tokio::select! {
            () = clock.not_due_check_now(clock.wall_deadline(mark)) => {}
            () = &mut run => panic!("handover stopped before first mark"),
        }
        clock.advance_to(mark).unwrap();
        let backoff = clock.monotonic_now().after(REOPEN_RETRY_BACKOFF);
        tokio::select! {
            () = clock.not_due_check_now(backoff) => {}
            () = &mut run => panic!("handover stopped before retrying the reopen"),
        }
        let first_error = tokio::select! {
            err = errors.recv() => err.expect("expected reported reopen failure"),
            () = &mut run => panic!("handover stopped before reporting the reopen failure"),
        };
        assert!(matches!(
            first_error,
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
        run.await;
        assert!(errors.try_recv().is_err());
    }
    assert_eq!(offer.0.load(Ordering::Relaxed), 0);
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
    let stop = CustodyStop::new();
    let offer = Arc::new(NeverOffer(AtomicUsize::new(0)));
    let runner = WakeHandoverRunner::new(
        Some(offer.clone()),
        inbox.clone(),
        clock.clone(),
        stop.0.subscribe(),
    );
    let err = sqlite_write_failure(root.path()).await;
    runner
        .faults
        .lock()
        .unwrap()
        .save_faults
        .push_back(SaveFault::ReopenOnly(err));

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
    assert_eq!(offer.0.load(Ordering::Relaxed), 1);
    drop(inbox);
    assert_restart_offers(root.path(), clock, record).await;
}

async fn sqlite_write_failure(root: &std::path::Path) -> InboxStoreError {
    use switchboard_machine_core_store::MachineLocalStoreError;

    let unavailable = root.join("missing-directory").join("machine.sqlite");
    let Err(MachineLocalStoreError::Database(error)) = MachineLocalStore::open(&unavailable).await
    else {
        panic!("expected SQLite to reject a missing parent directory");
    };
    error.into()
}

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

async fn assert_unstarted_claim_reopens(interrupt: InterruptClaim) {
    let fixture = ClaimFixture::new().await;
    let (clock, inbox) = (&fixture.clock, &fixture.inbox);
    let stop = CustodyStop::new();
    let mark = next_mark_after(clock.now());
    let claim_clock = Arc::new(ClaimClock {
        clock: clock.clone(),
        utc_reads: AtomicUsize::new(0),
        interrupt,
        stop: stop.clone(),
    });
    let offer = Arc::new(NeverOffer(AtomicUsize::new(0)));
    let runner = WakeHandoverRunner::new(
        Some(offer.clone()),
        inbox.clone(),
        claim_clock.clone(),
        stop.0.subscribe(),
    );
    let stop_gate = if matches!(interrupt, InterruptClaim::StopBeforePort) {
        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        runner.faults.lock().unwrap().after_claim = Some((arrived_tx, release_rx));
        Some((arrived_rx, release_tx))
    } else {
        None
    };
    let mut errors = Vec::new();
    {
        let mut run = pin!(runner.run(|error| errors.push(error)));
        tokio::select! {
            () = clock.not_due_check_now(clock.wall_deadline(mark)) => {}
            () = &mut run => panic!("handover stopped before the mark"),
        }
        clock.advance_to(mark).unwrap();
        if let Some((arrived_rx, release_tx)) = stop_gate {
            tokio::select! {
                res = arrived_rx => res.unwrap(),
                () = &mut run => panic!("handover stopped before reaching after_claim gate"),
            }
            stop.request();
            let _ = release_tx.send(());
        }
        run.await;
    }

    assert!(errors.is_empty(), "{errors:?}");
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
    async fn new() -> Self {
        Self::with_delivery(MessageDelivery::Auto).await
    }
    async fn with_delivery(delivery: MessageDelivery) -> Self {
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
                delivery: Some(delivery),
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

struct KnownSessions;

impl crate::recipient_sessions::RecipientSessionDirectory for KnownSessions {
    fn query_recipient_session<'lookup>(
        &'lookup self,
        _session_id: &'lookup workspace_ids::SessionId,
    ) -> Pin<
        Box<
            dyn Future<Output = crate::recipient_sessions::RecipientSessionAnswer> + Send + 'lookup,
        >,
    > {
        Box::pin(ready(
            crate::recipient_sessions::RecipientSessionAnswer::KnownOnce,
        ))
    }
}

struct RecordAcceptedTargets {
    clock: Arc<ManualClock>,
    delivered: Arc<std::sync::Mutex<Vec<SessionRef>>>,
    notified: mpsc::UnboundedSender<SessionRef>,
}

impl WakeDeliveryPort for RecordAcceptedTargets {
    fn deliver_wake(&self, request: WakeDeliveryRequest) -> WakeDeliveryFuture<'_> {
        let accepted_at = self.clock.utc_now();
        if let Ok(mut list) = self.delivered.lock() {
            list.push(request.target.clone());
        }
        let _ = self.notified.send(request.target);
        Box::pin(ready(Ok(WakeHandoverOutcome::Accepted { accepted_at })))
    }
}

#[tokio::test]
async fn higher_generation_wake_target_change_between_scan_and_claim_blocks_old_target_delivery() {
    use central_link_client::ValidatedDeliveryOffer;
    use central_link_protocol::{AttachmentGeneration, DeliveryMessage};

    let root = tempfile::tempdir().unwrap();
    let clock =
        Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(1_763_380_800_000)).unwrap());
    let machine_id: workspace_ids::MachineId =
        "019f0000-0000-7000-8000-000000000021".parse().unwrap();
    let target_a = SessionRef {
        machine_id: machine_id.clone(),
        session_id: "wake-target-a".parse().unwrap(),
    };
    let target_b = SessionRef {
        machine_id: machine_id.clone(),
        session_id: "wake-target-b".parse().unwrap(),
    };
    let message_id: MessageId = "019f0000-0000-7000-8000-000000000022".parse().unwrap();
    let wake_id: WakeId = "019f0000-0000-7000-8000-000000000023".parse().unwrap();

    let make_offer = |target: &SessionRef, generation: u64| {
        let record = MessageRecord::queued_central(
            message_id.clone(),
            target.clone(),
            MessageBody::Wake {
                wake_id: wake_id.clone(),
                text: PostText::try_from("wake moved to new local target".to_owned()).unwrap(),
                delivery: Some(MessageDelivery::Auto),
                generation_guard: None,
            },
            clock.utc_now(),
        );
        ValidatedDeliveryOffer::new(Box::new(DeliveryMessage::System(record)), None)
            .unwrap()
            .with_target_generation(Some(AttachmentGeneration::try_from(generation).unwrap()))
    };

    let store = InboxStore::new(
        MachineLocalStore::open(&root.path().join("wake_cas.sqlite"))
            .await
            .unwrap(),
    );
    let inbox: SharedRecipientInbox = Arc::new(Mutex::new(RecipientInbox::new(
        store,
        machine_id,
        Arc::new(KnownSessions),
        clock.clone(),
    )));

    // 1. Accept initial wake offer at g1 for target_a through normal offer intake.
    let g1_offer = make_offer(&target_a, 1);
    let kept_g1 = inbox
        .lock()
        .await
        .receive_offer(g1_offer, clock.utc_now())
        .await
        .unwrap();
    assert!(matches!(
        kept_g1,
        crate::recipient_inbox::InboxOfferResult::Recorded { .. }
    ));

    // 2. Start WakeHandoverRunner with a causal hold between scan and claim.
    let delivered = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (notified_tx, mut notified_rx) = mpsc::unbounded_channel();
    let port = Arc::new(RecordAcceptedTargets {
        clock: clock.clone(),
        delivered: delivered.clone(),
        notified: notified_tx,
    });
    let stop = CustodyStop::new();
    let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let runner =
        WakeHandoverRunner::new(Some(port), inbox.clone(), clock.clone(), stop.0.subscribe());
    runner.faults.lock().unwrap().before_claim = Some((arrived_tx, release_rx));
    let runner_task = tokio::spawn(async move {
        runner
            .run(|error| panic!("unexpected wake runner error: {error:?}"))
            .await;
    });

    // Advance to the first minute mark so runner scans M (target_a, Waiting) and pauses before claim.
    clock.advance(Duration::from_secs(60)).unwrap();
    arrived_rx.await.unwrap();

    // 3. While runner is paused between scan and claim, deliver higher-generation g3 offer for target_b!
    let g3_offer = make_offer(&target_b, 3);
    let kept_g3 = inbox
        .lock()
        .await
        .receive_offer(g3_offer, clock.utc_now())
        .await
        .unwrap();
    assert!(matches!(
        kept_g3,
        crate::recipient_inbox::InboxOfferResult::Recorded { .. }
    ));

    // 4. Release the stale target_a claim attempt: CAS MUST reject it -> ZERO calls to target_a!
    release_tx.send(()).unwrap();
    tokio::task::yield_now().await;
    assert!(
        delivered.lock().unwrap().is_empty(),
        "stale target_a scan must not deliver after g3 moved wake to target_b"
    );

    // 5. Advance to the next minute mark: fresh scan claims target_b and delivers ONCE to target_b!
    clock.advance(Duration::from_secs(60)).unwrap();
    let delivered_target = notified_rx.recv().await.unwrap();
    assert_eq!(delivered_target, target_b);
    stop.request();
    runner_task.await.unwrap();

    assert_eq!(*delivered.lock().unwrap(), vec![target_b.clone()]);
    let scan = inbox.lock().await.store.scan_wake_handoffs().await.unwrap();
    assert!(scan.corrupt_rows.is_empty());
    let [row] = scan.healthy.as_slice() else {
        panic!("expected 1 wake handoff row, got {}", scan.healthy.len());
    };
    assert_eq!(row.target, target_b);
    assert_eq!(row.target_generation, Some(3));
    assert!(matches!(
        row.handoff,
        WakeHandoff::Seen {
            receipt: HandoffReceiptState::Owed,
            ..
        }
    ));
}

#[tokio::test]
async fn rex_slow_consumer_does_not_delay_wake_handover_completion() {
    let fixture = ClaimFixture::new().await;
    let stop = CustodyStop::new();
    let clock = fixture.clock.clone();
    let (send, mut recv) = mpsc::unbounded_channel();
    let (offered_tx, offered_rx) = tokio::sync::oneshot::channel();
    let slow_clock = clock.clone();
    let worker = tokio::spawn(async move {
        let id = recv.recv().await.unwrap();
        let _ = offered_tx.send(());
        slow_clock.sleep_for(Duration::from_secs(10)).await;
        id
    });
    let runner = WakeHandoverRunner::new(
        Some(Arc::new(ObserveOffer(send))),
        fixture.inbox.clone(),
        clock.clone(),
        stop.0.subscribe(),
    );
    let mark = next_mark_after(clock.now());
    let runner_task = tokio::spawn(async move {
        runner.run(|error| panic!("{error:?}")).await;
    });
    clock.advance_to(mark).unwrap();
    let at_mark = clock.monotonic_now();
    offered_rx.await.unwrap();
    loop {
        let scan = fixture
            .inbox
            .lock()
            .await
            .store
            .scan_wake_handoffs()
            .await
            .unwrap();
        if scan.healthy.iter().any(|row| {
            row.message_id == fixture.record.message_id && row.handoff == WakeHandoff::Waiting
        }) {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(clock.monotonic_now(), at_mark);
    stop.request();
    runner_task.await.unwrap();
    clock
        .not_due_check_now(at_mark.after(Duration::from_secs(10)))
        .await;
    clock.advance(Duration::from_secs(10)).unwrap();
    assert_eq!(worker.await.unwrap(), fixture.record.message_id);
}

#[path = "wake_handover_concurrency_test.rs"]
mod concurrency_tests;

#[tokio::test]
async fn turn_completion_reoffers_deferred_queue_once_without_another_mark() {
    struct BusyPort {
        rescan: Arc<tokio::sync::Notify>,
        offers: mpsc::UnboundedSender<WakeHandoverOutcome>,
        busy: std::sync::atomic::AtomicBool,
        clock: Arc<ManualClock>,
    }
    impl WakeDeliveryPort for BusyPort {
        fn wake_rescan(&self) -> Option<Arc<tokio::sync::Notify>> {
            Some(self.rescan.clone())
        }
        fn deliver_wake(&self, request: WakeDeliveryRequest) -> WakeDeliveryFuture<'_> {
            assert_eq!(request.delivery, MessageDelivery::Queue);
            let result = if self.busy.load(Ordering::Acquire) {
                WakeHandoverOutcome::Deferred
            } else {
                WakeHandoverOutcome::Accepted {
                    accepted_at: self.clock.utc_now(),
                }
            };
            self.offers.send(result).unwrap();
            Box::pin(ready(Ok(result)))
        }
    }
    let fixture = ClaimFixture::with_delivery(MessageDelivery::Queue).await;
    let clock = fixture.clock.clone();
    let (offers, mut receive) = mpsc::unbounded_channel();
    let port = Arc::new(BusyPort {
        rescan: Arc::default(),
        offers,
        busy: true.into(),
        clock: clock.clone(),
    });
    let stop = CustodyStop::new();
    let runner = WakeHandoverRunner::new(
        Some(port.clone()),
        fixture.inbox.clone(),
        clock.clone(),
        stop.0.subscribe(),
    );
    let task = tokio::spawn(runner.run(|e| panic!("{e:?}")));
    clock.advance_to(next_mark_after(clock.now())).unwrap();
    assert_eq!(receive.recv().await, Some(WakeHandoverOutcome::Deferred));
    port.busy.store(false, Ordering::Release);
    port.rescan.notify_one();
    assert_eq!(
        receive.recv().await,
        Some(WakeHandoverOutcome::Accepted {
            accepted_at: clock.utc_now()
        })
    );
    stop.request();
    task.await.unwrap();
    assert!(receive.try_recv().is_err());
    let scan = fixture
        .inbox
        .lock()
        .await
        .store
        .scan_wake_handoffs()
        .await
        .unwrap();
    assert!(
        scan.healthy
            .iter()
            .any(|row| row.message_id == fixture.record.message_id
                && matches!(row.handoff, WakeHandoff::Seen { .. }))
    );
}
