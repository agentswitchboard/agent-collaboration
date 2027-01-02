//! Deterministic `ManualClock` unit and Hegel property tests for `RecipientInbox::keep_shared_offer`
//! post-lock `saved_delivery` budget handling (T-0381).

use std::{
    future::{Future, pending},
    pin::Pin,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use central_link_client::ValidatedDeliveryOffer;
use central_link_protocol::{DeliveryMessage, DirectOfferBody, DirectOfferMessage, TimeLeft};
use hegel::generators as gs;
use router_clock::{ClockInstant, ClockNow as _, ManualClock, RuntimeClock};
use runtime_primitives::SyncTime;
use switchboard_machine_core_store::{
    InboxDecision, InboxRefusalReason, InboxStore, MachineLocalStore,
};
use tokio::sync::{Mutex, oneshot, watch};
use workspace_ids::{MachineId, MessageId, SessionId, SessionRef};
use workspace_model::{
    PostText,
    central_mail::{MessageDelivery, MessageSender, MessageState},
};

use super::{InboxCustodyError, InboxOfferResult, RecipientInbox};
use crate::recipient_sessions::{
    DeliveryKind, RECIPIENT_LOOKUP_BUDGET, RecipientSessionAnswer, RecipientSessionDirectory,
    SavedDelivery, SavedDeliveryRead,
};

const START_MS: i64 = 1_763_380_800_000;
const BUDGET_MS: u64 = 10_000;

struct YieldThen(usize);

impl Future for YieldThen {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 > 0 {
            self.0 -= 1;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        Poll::Ready(())
    }
}

#[derive(Clone, Copy, Debug)]
enum PostLockSavedMode {
    Resolve(usize, Duration, SavedDelivery),
    StallForever,
}

#[derive(Clone, Copy)]
struct CaseSpec {
    msg_idx: u64,
    lookup_delay: Duration,
    answer: RecipientSessionAnswer,
    contention: Duration,
    saved: PostLockSavedMode,
}

impl CaseSpec {
    fn expired_known(msg_idx: u64, contention: Duration, saved: PostLockSavedMode) -> Self {
        Self {
            msg_idx,
            lookup_delay: RECIPIENT_LOOKUP_BUDGET,
            answer: RecipientSessionAnswer::KnownOnce,
            contention,
            saved,
        }
    }
}

struct ControlledLookupDirectory {
    clock: Arc<ManualClock>,
    spec: CaseSpec,
    lookup_release: StdMutex<Option<oneshot::Receiver<()>>>,
    lookup_started: watch::Sender<usize>,
    lookup_finished: watch::Sender<usize>,
    saved_started: watch::Sender<usize>,
}

impl RecipientSessionDirectory for ControlledLookupDirectory {
    fn saved_delivery<'a>(&'a self, _: &'a SessionId, _: DeliveryKind) -> SavedDeliveryRead<'a> {
        let (mode, clock, started) = (
            self.spec.saved,
            self.clock.clone(),
            self.saved_started.clone(),
        );
        Box::pin(async move {
            started.send_modify(|c| *c += 1);
            match mode {
                PostLockSavedMode::Resolve(yields, delay, outcome) => {
                    if yields > 0 {
                        YieldThen(yields).await;
                    }
                    if !delay.is_zero() {
                        clock.sleep_for(delay).await;
                    }
                    outcome
                }
                PostLockSavedMode::StallForever => pending().await,
            }
        })
    }

    fn query_recipient_session<'a>(
        &'a self,
        _: &'a SessionId,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'a>> {
        Box::pin(std::future::ready(self.spec.answer))
    }

    fn query_until<'a>(
        &'a self,
        _: &'a SessionId,
        clock: &'a dyn RuntimeClock,
        _: ClockInstant,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'a>> {
        let (delay, answer) = (self.spec.lookup_delay, self.spec.answer);
        let release = self.lookup_release.lock().unwrap().take();
        let (started, finished) = (self.lookup_started.clone(), self.lookup_finished.clone());
        Box::pin(async move {
            started.send_modify(|c| *c += 1);
            if let Some(rx) = release {
                let _ = rx.await;
            }
            if !delay.is_zero() {
                clock.sleep_for(delay).await;
            }
            finished.send_modify(|c| *c += 1);
            answer
        })
    }
}

fn machine_id() -> MachineId {
    "019f0000-0000-7000-8000-000000000011".parse().unwrap()
}

fn target_session() -> SessionRef {
    SessionRef {
        machine_id: machine_id(),
        session_id: "recipient-session".parse().unwrap(),
    }
}

fn message_id(index: u64) -> MessageId {
    format!("019f0000-0000-7000-8000-{index:012x}")
        .parse()
        .unwrap()
}

fn direct_offer(index: u64) -> ValidatedDeliveryOffer {
    let msg = DeliveryMessage::Direct(DirectOfferMessage {
        message_id: message_id(index),
        sender: MessageSender::Central,
        target: target_session(),
        body: DirectOfferBody::Direct {
            body: PostText::try_from("offer payload".to_owned()).unwrap(),
            delivery: MessageDelivery::Auto,
            reply_to: None,
        },
        state: MessageState::Queued,
        source: None,
    });
    ValidatedDeliveryOffer::new(Box::new(msg), Some(TimeLeft::try_from(123_000).unwrap())).unwrap()
}

struct KeepHarness {
    _root: tempfile::TempDir,
    clock: Arc<ManualClock>,
    inbox: Arc<Mutex<RecipientInbox>>,
    spec: CaseSpec,
    release_tx: Option<oneshot::Sender<()>>,
    lookup_started: watch::Receiver<usize>,
    lookup_finished: watch::Receiver<usize>,
    saved_started: watch::Receiver<usize>,
    task: tokio::task::JoinHandle<Result<InboxOfferResult, InboxCustodyError>>,
}

impl KeepHarness {
    async fn start(spec: CaseSpec, stop: impl Future<Output = ()> + Send + 'static) -> Self {
        let clock =
            Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(START_MS)).unwrap());
        let (release_tx, release_rx) = (!spec.contention.is_zero()).then(oneshot::channel).unzip();
        let ((ls_tx, lookup_started), (lf_tx, lookup_finished), (ss_tx, saved_started)) =
            (watch::channel(0), watch::channel(0), watch::channel(0));
        let dir = Arc::new(ControlledLookupDirectory {
            clock: clock.clone(),
            spec,
            lookup_release: StdMutex::new(release_rx),
            lookup_started: ls_tx,
            lookup_finished: lf_tx,
            saved_started: ss_tx,
        });
        let root = tempfile::tempdir().unwrap();
        let store = InboxStore::new(
            MachineLocalStore::open(&root.path().join("machine_local.sqlite"))
                .await
                .unwrap(),
        );
        let inbox = Arc::new(Mutex::new(RecipientInbox::new(
            store,
            machine_id(),
            dir,
            clock.clone(),
        )));
        let offer = inbox
            .lock()
            .await
            .start_offer(direct_offer(spec.msg_idx), clock.utc_now())
            .unwrap();
        let task_inbox = inbox.clone();
        let task = tokio::spawn(async move {
            RecipientInbox::keep_shared_offer(&task_inbox, offer, stop).await
        });
        Self {
            _root: root,
            clock,
            inbox,
            spec,
            release_tx,
            lookup_started,
            lookup_finished,
            saved_started,
            task,
        }
    }

    /// Drives lookup + optional inbox lock contention, proving `saved_delivery` cannot start
    /// before `inbox.lock()` is re-acquired, and returns `recheck_start`.
    async fn drive_to_recheck(&mut self, expect_saved: bool) -> ClockInstant {
        self.lookup_started.wait_for(|&c| c == 1).await.unwrap();
        let held = if self.spec.contention.is_zero() {
            None
        } else {
            Some(self.inbox.lock().await)
        };
        if let Some(tx) = self.release_tx.take() {
            tx.send(()).unwrap();
        }
        if !self.spec.lookup_delay.is_zero() {
            self.clock
                .not_due_check_now(self.clock.monotonic_now().after(self.spec.lookup_delay))
                .await;
            self.clock.advance(self.spec.lookup_delay).unwrap();
        }
        self.lookup_finished.wait_for(|&c| c == 1).await.unwrap();
        if let Some(guard) = held {
            tokio::task::yield_now().await;
            assert_eq!(*self.saved_started.borrow(), 0);
            self.clock.advance(self.spec.contention).unwrap();
            tokio::task::yield_now().await;
            assert_eq!(*self.saved_started.borrow(), 0);
            drop(guard);
        }
        if expect_saved {
            self.saved_started.wait_for(|&c| c == 1).await.unwrap();
        }
        self.clock.monotonic_now()
    }
}

async fn assert_custody(
    locked: &mut RecipientInbox,
    expect_retry: bool,
    expect_waiting: Option<MessageId>,
    expect_receipt: Option<InboxDecision>,
) {
    assert_eq!(locked.needs_local_retry(), expect_retry);
    let waiting = locked.waiting_for_session(&target_session()).await.unwrap();
    let got_ids: Vec<_> = waiting.iter().map(|m| m.message_id.clone()).collect();
    assert_eq!(got_ids, expect_waiting.into_iter().collect::<Vec<_>>());
    let receipts = locked.store.pending_receipts().await.unwrap().healthy;
    let got_decisions: Vec<_> = receipts.iter().map(|r| r.decision).collect();
    assert_eq!(
        got_decisions,
        expect_receipt.into_iter().collect::<Vec<_>>()
    );
}

async fn assert_stalled_timeout(h: KeepHarness, recheck_start: ClockInstant, pre_step: Duration) {
    let fresh_deadline = recheck_start.after(RECIPIENT_LOOKUP_BUDGET);
    h.clock.not_due_check_now(fresh_deadline).await;
    assert!(!h.task.is_finished() && h.inbox.try_lock().is_err());
    h.clock.advance(RECIPIENT_LOOKUP_BUDGET - pre_step).unwrap();
    h.clock.not_due_check_now(fresh_deadline).await;
    assert!(!h.task.is_finished() && h.inbox.try_lock().is_err());
    h.clock.advance(pre_step).unwrap();
    assert_eq!(
        h.task.await.unwrap().unwrap(),
        InboxOfferResult::LookupDeferred
    );
    assert_eq!(h.clock.monotonic_now(), fresh_deadline);
    let mut locked = h
        .inbox
        .try_lock()
        .expect("timed-out saved_delivery must unlock");
    assert_custody(&mut locked, true, None, None).await;
}

async fn assert_expired_saved(msg_idx: u64, contention: Duration, outcome: SavedDelivery) {
    let spec = CaseSpec::expired_known(
        msg_idx,
        contention,
        PostLockSavedMode::Resolve(1, Duration::ZERO, outcome),
    );
    let mut h = KeepHarness::start(spec, pending()).await;
    h.drive_to_recheck(true).await;
    let (exp_res, exp_retry, exp_wait, exp_rcpt) =
        expected_for_answer(saved_to_answer(outcome).0, msg_idx);
    assert_eq!(h.task.await.unwrap().unwrap(), exp_res);
    assert_custody(&mut *h.inbox.lock().await, exp_retry, exp_wait, exp_rcpt).await;
}

#[tokio::test]
async fn expired_lookup_async_saved_delivery_unrestricted_accepts_and_persists() {
    for (idx, contention) in [Duration::ZERO, Duration::from_secs(2)]
        .into_iter()
        .enumerate()
    {
        assert_expired_saved(100 + idx as u64, contention, SavedDelivery::Unrestricted).await;
    }
}

#[tokio::test]
async fn expired_lookup_async_saved_delivery_closed_refuses_without_waiting_handoff() {
    assert_expired_saved(200, Duration::ZERO, SavedDelivery::Closed).await;
}

#[tokio::test]
async fn expired_lookup_async_saved_delivery_unavailable_defers_for_retry() {
    assert_expired_saved(300, Duration::ZERO, SavedDelivery::Unavailable).await;
}

#[tokio::test]
async fn stalled_post_lock_saved_delivery_times_out_at_fresh_budget_and_releases_lock() {
    let spec =
        CaseSpec::expired_known(400, Duration::from_secs(2), PostLockSavedMode::StallForever);
    let mut h = KeepHarness::start(spec, pending()).await;
    let recheck_start = h.drive_to_recheck(true).await;
    assert_stalled_timeout(h, recheck_start, Duration::from_secs(1)).await;
}

#[tokio::test]
async fn stop_signal_cancels_pending_post_lock_saved_delivery_after_expired_lookup() {
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let spec = CaseSpec::expired_known(500, Duration::ZERO, PostLockSavedMode::StallForever);
    let mut h = KeepHarness::start(spec, async move {
        let _ = stop_rx.await;
    })
    .await;
    let recheck_start = h.drive_to_recheck(true).await;
    h.clock
        .not_due_check_now(recheck_start.after(RECIPIENT_LOOKUP_BUDGET))
        .await;
    assert!(h.inbox.try_lock().is_err());

    stop_tx.send(()).unwrap();
    assert_eq!(
        h.task.await.unwrap().unwrap(),
        InboxOfferResult::LookupDeferred
    );
    assert_eq!(h.clock.monotonic_now(), recheck_start);
    let mut locked = h
        .inbox
        .try_lock()
        .expect("cancelled saved_delivery must unlock");
    assert_custody(&mut locked, false, None, None).await;
}

fn expected_for_answer(
    answer: RecipientSessionAnswer,
    msg_idx: u64,
) -> (
    InboxOfferResult,
    bool,
    Option<MessageId>,
    Option<InboxDecision>,
) {
    let refused = |reason| {
        let d = InboxDecision::Refused { reason };
        (
            InboxOfferResult::Recorded { decision: d },
            false,
            None,
            Some(d),
        )
    };
    match answer {
        RecipientSessionAnswer::KnownOnce => (
            InboxOfferResult::Recorded {
                decision: InboxDecision::Accepted,
            },
            false,
            Some(message_id(msg_idx)),
            Some(InboxDecision::Accepted),
        ),
        RecipientSessionAnswer::SessionClosed => refused(InboxRefusalReason::SessionClosed),
        RecipientSessionAnswer::UnknownSession => refused(InboxRefusalReason::UnknownSession),
        RecipientSessionAnswer::AmbiguousSession => refused(InboxRefusalReason::AmbiguousSession),
        RecipientSessionAnswer::CouldNotTell => {
            (InboxOfferResult::LookupDeferred, true, None, None)
        }
    }
}

fn saved_to_answer(outcome: SavedDelivery) -> (RecipientSessionAnswer, Reach) {
    match outcome {
        SavedDelivery::Unrestricted => (RecipientSessionAnswer::KnownOnce, Reach::Unrestricted),
        SavedDelivery::Closed => (RecipientSessionAnswer::SessionClosed, Reach::Closed),
        SavedDelivery::Unavailable => (RecipientSessionAnswer::CouldNotTell, Reach::Unavailable),
    }
}

#[derive(Clone, Copy, Debug)]
#[repr(usize)]
enum Reach {
    ExpiredAccepted = 0,
    ContentionPastDeadlineAccepted,
    ExpiredNearBudgetAccepted,
    Unrestricted,
    Closed,
    Unavailable,
    Stalled,
    StalledWithContention,
    Yield0,
    AsyncYield,
    NonKnownOnceSkippedSaved,
}

#[derive(Default)]
struct ReachCounts([AtomicUsize; 11]);

impl ReachCounts {
    fn hit(&self, kind: Reach) {
        self.0[kind as usize].fetch_add(1, Ordering::Relaxed);
    }

    fn assert_all_reached(&self, seed: u64) {
        use Reach::*;
        for kind in [
            ExpiredAccepted,
            ContentionPastDeadlineAccepted,
            ExpiredNearBudgetAccepted,
            Unrestricted,
            Closed,
            Unavailable,
            Stalled,
            StalledWithContention,
            Yield0,
            AsyncYield,
            NonKnownOnceSkippedSaved,
        ] {
            assert!(
                self.0[kind as usize].load(Ordering::Relaxed) > 0,
                "Hegel seed {seed:#x} never reached required outcome `{kind:?}`"
            );
        }
    }
}

#[test]
fn generated_post_lock_saved_delivery_respects_fresh_budget_and_outcomes() {
    const SEED: u64 = 0x0381_2027;
    assert_eq!(RECIPIENT_LOOKUP_BUDGET, Duration::from_millis(BUDGET_MS));
    let counts = Arc::new(ReachCounts::default());
    let case_seq = Arc::new(AtomicUsize::new(1000));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let counts_ref = counts.clone();

    hegel::Hegel::new(move |case| {
        let answer = match case.draw(gs::integers::<u8>().min_value(0).max_value(9)) {
            0 => RecipientSessionAnswer::SessionClosed,
            1 => RecipientSessionAnswer::UnknownSession,
            2 => RecipientSessionAnswer::AmbiguousSession,
            3 => RecipientSessionAnswer::CouldNotTell,
            _ => RecipientSessionAnswer::KnownOnce,
        };
        // Shape lookup duration across [0, BUDGET] so exact bounds (0, BUDGET-1ms, BUDGET) hit.
        let lookup_ms = match case.draw(gs::integers::<u8>().min_value(0).max_value(4)) {
            0 => 0,
            1 => BUDGET_MS - 1,
            2 | 3 => BUDGET_MS,
            _ => case.draw(gs::integers::<u64>().min_value(1).max_value(BUDGET_MS - 1)),
        };
        let contention_ms = if case.draw(gs::integers::<u8>().min_value(0).max_value(2)) == 0 {
            0
        } else {
            case.draw(gs::integers::<u64>().min_value(1).max_value(3_000))
        };
        let yields = case.draw(gs::integers::<usize>().min_value(0).max_value(3));
        let tag = case.draw(gs::integers::<u8>().min_value(0).max_value(3));
        let saved_ms = if tag == 3 {
            0
        } else {
            match case.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
                0 => 0,
                1 => case.draw(
                    gs::integers::<u64>()
                        .min_value(5_000)
                        .max_value(BUDGET_MS - 1),
                ),
                _ => case.draw(gs::integers::<u64>().min_value(1).max_value(BUDGET_MS - 1)),
            }
        };
        let delay = Duration::from_millis(saved_ms);
        let saved = match tag {
            0 => PostLockSavedMode::Resolve(yields, delay, SavedDelivery::Unrestricted),
            1 => PostLockSavedMode::Resolve(yields, delay, SavedDelivery::Closed),
            2 => PostLockSavedMode::Resolve(yields, delay, SavedDelivery::Unavailable),
            _ => PostLockSavedMode::StallForever,
        };
        let offer_idx = case_seq.fetch_add(1, Ordering::Relaxed) as u64;
        let spec = CaseSpec {
            msg_idx: offer_idx,
            lookup_delay: Duration::from_millis(lookup_ms),
            answer,
            contention: Duration::from_millis(contention_ms),
            saved,
        };

        rt.block_on(async {
            let mut h = KeepHarness::start(spec, pending()).await;
            let is_known = answer == RecipientSessionAnswer::KnownOnce;
            let recheck_start = h.drive_to_recheck(is_known).await;
            if !is_known {
                let res = h.task.await.unwrap().unwrap();
                assert_eq!(*h.saved_started.borrow(), 0);
                let (exp_res, exp_retry, exp_wait, exp_rcpt) =
                    expected_for_answer(answer, offer_idx);
                assert_eq!(res, exp_res);
                assert_custody(&mut *h.inbox.lock().await, exp_retry, exp_wait, exp_rcpt).await;
                counts_ref.hit(Reach::NonKnownOnceSkippedSaved);
                return;
            }
            match saved {
                PostLockSavedMode::Resolve(_, delay, outcome) => {
                    if !delay.is_zero() {
                        h.clock.not_due_check_now(recheck_start.after(delay)).await;
                        assert!(h.inbox.try_lock().is_err());
                        h.clock.advance(delay).unwrap();
                    }
                    let res = h.task.await.unwrap().unwrap();
                    assert_eq!(h.clock.monotonic_now(), recheck_start.after(delay));
                    let (mapped, reach) = saved_to_answer(outcome);
                    let (exp_res, exp_retry, exp_wait, exp_rcpt) =
                        expected_for_answer(mapped, offer_idx);
                    assert_eq!(res, exp_res);
                    assert_custody(&mut *h.inbox.lock().await, exp_retry, exp_wait, exp_rcpt).await;
                    counts_ref.hit(reach);
                    if outcome == SavedDelivery::Unrestricted {
                        if lookup_ms == BUDGET_MS && yields >= 1 {
                            counts_ref.hit(Reach::ExpiredAccepted);
                        }
                        if lookup_ms + contention_ms > BUDGET_MS && yields >= 1 {
                            counts_ref.hit(Reach::ContentionPastDeadlineAccepted);
                        }
                        if lookup_ms == BUDGET_MS && saved_ms >= 5_000 {
                            counts_ref.hit(Reach::ExpiredNearBudgetAccepted);
                        }
                    }
                    counts_ref.hit(if yields == 0 {
                        Reach::Yield0
                    } else {
                        Reach::AsyncYield
                    });
                }
                PostLockSavedMode::StallForever => {
                    assert_stalled_timeout(h, recheck_start, Duration::from_millis(1)).await;
                    counts_ref.hit(Reach::Stalled);
                    if contention_ms > 0 {
                        counts_ref.hit(Reach::StalledWithContention);
                    }
                }
            }
        });
    })
    .settings(hegel::Settings::new().test_cases(96).seed(Some(SEED)))
    .run();

    counts.assert_all_reached(SEED);
}
