//! Transport harness for `approval_saturation_hegel_test.rs`.

#[path = "approval_saturation_hegel_store.rs"]
mod store;

pub(super) use self::store::{EndSessionLoan, FaultyStoreTx, SeedBurstLoan};

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use approval_request_protocol::{DeliverEndingReply, DeliverEndingRequest, RouterRunId};
use central_link_protocol::{
    HandledMacCalls, MAX_PENDING_TYPED_CALLS, MacCallAddress, MacCallDeliveryKey, MacCallKind,
    MacCallSkip, SocketMacCallState, TypedCallResult,
    approval_rpc::{ApprovalHolderTarget, ApprovalNoticeReply},
};
use collaboration_central_core::{LinkCallCompletion, ValidatedMachineConnection};
use fleet_approvals::CommittedApprovalNotice;
use fleet_rpc::{CallFailure, Envelope};
use tokio::sync::{Notify, oneshot};
use workspace_ids::ApprovalRequestId;

use crate::{
    ApprovalAttemptEnd, ApprovalDeliveryTransport, ApprovalMacCall, ApprovalMacCallSkip,
    ApprovalTry, EndingSendOutcome, NoticeAnswer, SelectedApprovalSocket, SocketApprovalRounds,
    approval_delivery::ApprovalDelivery,
};

enum PendingMacCall {
    Ending {
        id: ApprovalRequestId,
        target: ApprovalHolderTarget,
        reply: oneshot::Sender<Result<EndingSendOutcome, CallFailure>>,
    },
    Notice {
        reply: oneshot::Sender<Result<ApprovalMacCall<NoticeAnswer>, CallFailure>>,
    },
}

struct LiveSocket {
    rounds: Arc<SocketApprovalRounds>,
    ledger: SocketMacCallState,
}

impl LiveSocket {
    fn open() -> Self {
        let mut ledger = SocketMacCallState::default();
        ledger
            .announce(central_link_protocol::MacCapabilities {
                handled_calls: HandledMacCalls::try_from(vec![
                    MacCallKind::DeliverEnding,
                    MacCallKind::ApprovalNotice,
                ])
                .unwrap(),
            })
            .unwrap();
        Self {
            rounds: Arc::new(SocketApprovalRounds::default()),
            ledger,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MacAnswerMode {
    Received,
    HolderNotReady,
    Silent,
}

struct TaskDoneGuard {
    active_tasks: Arc<AtomicUsize>,
    events: Arc<Notify>,
}

impl Drop for TaskDoneGuard {
    fn drop(&mut self) {
        self.active_tasks.fetch_sub(1, Ordering::SeqCst);
        self.events.notify_one();
    }
}

pub(super) struct HegelLedgerTransport {
    machine: ValidatedMachineConnection,
    run: RouterRunId,
    state: Mutex<Option<LiveSocket>>,
    in_flight: Mutex<Vec<PendingMacCall>>,
    settled_endings: Mutex<std::collections::BTreeSet<ApprovalRequestId>>,
    retry_waits: Mutex<Vec<oneshot::Sender<()>>>,
    socket_tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    driver_tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    active_socket_tasks: Arc<AtomicUsize>,
    active_driver_tasks: Arc<AtomicUsize>,
    finished_attempts: AtomicUsize,
    recovery_starts: AtomicUsize,
    recovery_progress: AtomicUsize,
    events: Arc<Notify>,
    pub(super) delivery: OnceLock<ApprovalDelivery<FaultyStoreTx>>,
    pub(super) saw_saturation: AtomicBool,
    pub(super) saw_typed_call_cap: AtomicBool,
    pub(super) saw_recovery_saturation_96: AtomicBool,
    pub(super) saw_recovery_typed_call_cap_64: AtomicBool,
    pub(super) saw_deferred_recovery: AtomicBool,
}

impl HegelLedgerTransport {
    pub(super) fn new(machine: ValidatedMachineConnection, run: RouterRunId) -> Self {
        Self {
            machine,
            run,
            state: Mutex::new(Some(LiveSocket::open())),
            in_flight: Mutex::new(Vec::new()),
            settled_endings: Mutex::new(std::collections::BTreeSet::new()),
            retry_waits: Mutex::new(Vec::new()),
            socket_tasks: Mutex::new(Vec::new()),
            driver_tasks: Mutex::new(Vec::new()),
            active_socket_tasks: Arc::new(AtomicUsize::new(0)),
            active_driver_tasks: Arc::new(AtomicUsize::new(0)),
            finished_attempts: AtomicUsize::new(0),
            recovery_starts: AtomicUsize::new(0),
            recovery_progress: AtomicUsize::new(0),
            events: Arc::new(Notify::new()),
            delivery: OnceLock::new(),
            saw_saturation: AtomicBool::new(false),
            saw_typed_call_cap: AtomicBool::new(false),
            saw_recovery_saturation_96: AtomicBool::new(false),
            saw_recovery_typed_call_cap_64: AtomicBool::new(false),
            saw_deferred_recovery: AtomicBool::new(false),
        }
    }

    pub(super) fn finished_attempts(&self) -> usize {
        self.finished_attempts.load(Ordering::SeqCst)
    }

    pub(super) fn recovery_starts(&self) -> usize {
        self.recovery_starts.load(Ordering::SeqCst)
    }

    pub(super) fn recovery_progress(&self) -> usize {
        self.recovery_progress.load(Ordering::SeqCst)
    }

    pub(super) fn active_socket_tasks(&self) -> usize {
        self.active_socket_tasks.load(Ordering::SeqCst)
    }

    pub(super) fn notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.events.notified()
    }

    fn notify_event(&self) {
        self.events.notify_one();
    }

    pub(super) fn current_rounds(&self) -> Option<Arc<SocketApprovalRounds>> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|live| live.rounds.clone())
    }

    pub(super) async fn drop_socket(&self) -> Option<Arc<SocketApprovalRounds>> {
        let previous = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .map(|live| live.rounds);
        let calls = std::mem::take(
            &mut *self
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for call in calls {
            match call {
                PendingMacCall::Ending { reply, .. } => {
                    let _ = reply.send(Err(CallFailure::AnswerLost));
                }
                PendingMacCall::Notice { reply } => {
                    let _ = reply.send(Err(CallFailure::AnswerLost));
                }
            }
        }
        let tasks = std::mem::take(
            &mut *self
                .socket_tasks
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for task in &tasks {
            task.abort();
        }
        let waits = std::mem::take(
            &mut *self
                .retry_waits
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        drop(waits);
        for task in tasks {
            let _ = task.await;
        }
        previous
    }

    pub(super) fn spawn_socket_task(&self, fut: impl Future<Output = ()> + 'static) {
        self.active_socket_tasks.fetch_add(1, Ordering::SeqCst);
        let guard = TaskDoneGuard {
            active_tasks: Arc::clone(&self.active_socket_tasks),
            events: Arc::clone(&self.events),
        };
        let handle = tokio::task::spawn_local(async move {
            let _guard = guard;
            fut.await;
        });
        self.socket_tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(handle);
    }

    pub(super) fn spawn_driver_task(&self, fut: impl Future<Output = ()> + 'static) {
        self.active_driver_tasks.fetch_add(1, Ordering::SeqCst);
        let guard = TaskDoneGuard {
            active_tasks: Arc::clone(&self.active_driver_tasks),
            events: Arc::clone(&self.events),
        };
        let handle = tokio::task::spawn_local(async move {
            let _guard = guard;
            fut.await;
        });
        self.driver_tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(handle);
    }

    pub(super) fn open_retry_waits(&self) -> usize {
        let mut waits = self
            .retry_waits
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        waits.retain(|wake| !wake.is_closed());
        waits.len()
    }

    pub(super) fn release_retry_waits(&self) -> usize {
        let waits = std::mem::take(
            &mut *self
                .retry_waits
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        let mut woken = 0;
        for wake in waits {
            if wake.send(()).is_ok() {
                woken += 1;
            }
        }
        woken
    }

    pub(super) fn reconnect(&self) -> Arc<SocketApprovalRounds> {
        let fresh = LiveSocket::open();
        let rounds = fresh.rounds.clone();
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = Some(fresh);
        rounds
    }

    /// Starts recovery on this socket's own task list synchronously (never awaited by caller).
    pub(super) fn schedule_socket_recovery(&self) {
        let Some(rounds) = self.current_rounds() else {
            return;
        };
        if rounds.mark_recovery_due_if_active(Some(self.run.clone()), true) {
            self.saw_deferred_recovery.store(true, Ordering::SeqCst);
            return;
        }
        let Some(delivery) = self.delivery.get().cloned() else {
            return;
        };
        let machine = self.machine.clone();
        let run = self.run.clone();
        self.recovery_starts.fetch_add(1, Ordering::SeqCst);
        self.spawn_socket_task(delivery.recover_round(machine, Some(run), true));
    }

    pub(super) fn all_socket_tasks_finished(&self) -> bool {
        if self.active_socket_tasks.load(Ordering::SeqCst) != 0 {
            return false;
        }
        let mut tasks = self
            .socket_tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        tasks.retain(|handle| !handle.is_finished());
        tasks.is_empty()
    }

    pub(super) fn all_tasks_finished(&self) -> bool {
        if self.active_driver_tasks.load(Ordering::SeqCst) != 0 {
            return false;
        }
        self.all_socket_tasks_finished()
    }

    pub(super) async fn join_driver_tasks(&self) {
        let tasks = std::mem::take(
            &mut *self
                .driver_tasks
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for handle in tasks {
            handle.await.unwrap();
        }
    }

    pub(super) async fn join_socket_tasks(&self) {
        let tasks = std::mem::take(
            &mut *self
                .socket_tasks
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for handle in tasks {
            let _ = handle.await;
        }
    }

    /// Claims one ledger slot guarded by `Drop` (for testing dropped attempts freeing a place).
    pub(super) fn claim_guarded_ending(
        &self,
        request_id: ApprovalRequestId,
    ) -> Option<TestAttempt> {
        let item = MacCallDeliveryKey::Ending(request_id, self.run.clone());
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let live = guard.as_mut()?;
        match ApprovalTry::New.claim(&mut live.ledger, item.clone()) {
            Ok(()) => Some(TestAttempt {
                transport: None,
                claimed_rounds: live.rounds.clone(),
                item: Some(item),
            }),
            Err(MacCallSkip::FirstSaturation { .. } | MacCallSkip::Saturated) => {
                self.saw_saturation.store(true, Ordering::SeqCst);
                None
            }
            Err(MacCallSkip::KindNotAdvertised | MacCallSkip::AlreadyOffered) => None,
        }
    }

    pub(super) fn attach_transport_to_attempt(
        self: &Arc<Self>,
        mut attempt: TestAttempt,
    ) -> TestAttempt {
        attempt.transport = Some(Arc::clone(self));
        attempt
    }

    pub(super) fn saturate_with_dummy(&self, request_id: ApprovalRequestId) {
        let item = MacCallDeliveryKey::Ending(request_id, self.run.clone());
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(live) = guard.as_mut()
            && matches!(
                ApprovalTry::New.claim(&mut live.ledger, item),
                Err(MacCallSkip::FirstSaturation { .. } | MacCallSkip::Saturated)
            )
        {
            self.saw_saturation.store(true, Ordering::SeqCst);
        }
    }

    pub(super) fn answer_random(&self, pick: usize) -> Option<ApprovalRequestId> {
        self.answer_random_with_mode(pick, |_| MacAnswerMode::Received)
            .0
    }

    pub(super) fn answer_random_with_mode(
        &self,
        pick: usize,
        choose_mode: impl FnOnce(&ApprovalRequestId) -> MacAnswerMode,
    ) -> (Option<ApprovalRequestId>, Option<MacAnswerMode>) {
        let mut queue = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if queue.is_empty() {
            return (None, None);
        }
        let index = pick % queue.len();
        let call = queue.swap_remove(index);
        drop(queue);
        match call {
            PendingMacCall::Ending { id, target, reply } => {
                let mode = choose_mode(&id);
                match mode {
                    MacAnswerMode::Received => {
                        let _ =
                            reply.send(Ok(EndingSendOutcome::Replied(TypedCallResult::Answered {
                                reply: Envelope {
                                    target,
                                    body: DeliverEndingReply::Received {},
                                },
                            })));
                        (Some(id), Some(mode))
                    }
                    MacAnswerMode::HolderNotReady => {
                        let _ =
                            reply.send(Ok(EndingSendOutcome::Replied(TypedCallResult::Answered {
                                reply: Envelope {
                                    target,
                                    body: DeliverEndingReply::HolderNotReady {},
                                },
                            })));
                        (None, Some(mode))
                    }
                    MacAnswerMode::Silent => {
                        let _ = reply.send(Err(CallFailure::AnswerLost));
                        (None, Some(mode))
                    }
                }
            }
            PendingMacCall::Notice { reply } => {
                let _ = reply.send(Ok(ApprovalMacCall::Attempted(Ok(
                    ApprovalNoticeReply::Received {},
                ))));
                (None, None)
            }
        }
    }

    pub(super) fn in_flight_len(&self) -> usize {
        self.in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

pub(super) struct TestAttempt {
    transport: Option<Arc<HegelLedgerTransport>>,
    claimed_rounds: Arc<SocketApprovalRounds>,
    item: Option<MacCallDeliveryKey>,
}

impl TestAttempt {
    fn finish(mut self, outcome: ApprovalAttemptEnd) {
        self.finish_item(outcome);
    }

    fn finish_item(&mut self, outcome: ApprovalAttemptEnd) {
        let Some(item) = self.item.take() else {
            return;
        };
        let Some(transport) = self.transport.take() else {
            return;
        };
        let resume = {
            let have_typed_call_room = transport.in_flight_len() < MAX_PENDING_TYPED_CALLS;
            let mut guard = transport
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.as_mut().is_some_and(|live| {
                Arc::ptr_eq(&live.rounds, &self.claimed_rounds)
                    && match outcome {
                        ApprovalAttemptEnd::Done => live.ledger.finish_done(&item),
                        ApprovalAttemptEnd::Settled => live.ledger.finish_settled(&item),
                        ApprovalAttemptEnd::Missed => live.ledger.finish(&item),
                        ApprovalAttemptEnd::Deferred => {
                            live.ledger.defer_for_capacity(&item, have_typed_call_room)
                        }
                    }
            })
        };
        if resume {
            transport.schedule_socket_recovery();
        }
        transport.finished_attempts.fetch_add(1, Ordering::SeqCst);
        transport.notify_event();
    }
}

impl Drop for TestAttempt {
    fn drop(&mut self) {
        self.finish_item(ApprovalAttemptEnd::Missed);
    }
}

pub(super) struct SharedLedgerTransport(pub(super) Arc<HegelLedgerTransport>);

impl ApprovalDeliveryTransport for SharedLedgerTransport {
    fn observe(&self, _observation: fleet_contracts::CentralObservation) {}

    fn rounds_for(
        &self,
        _address: &MacCallAddress,
        first_key: Option<&MacCallDeliveryKey>,
    ) -> Option<Arc<SocketApprovalRounds>> {
        let guard = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
        let live = guard.as_ref()?;
        if first_key.is_some_and(|key| live.ledger.remembers(key)) {
            return None;
        }
        Some(live.rounds.clone())
    }

    fn rounds_for_machine(
        &self,
        _machine: &ValidatedMachineConnection,
    ) -> Option<Arc<SocketApprovalRounds>> {
        self.0.current_rounds()
    }

    fn wait_for_retry(&self) -> LinkCallCompletion {
        let (tx, rx) = oneshot::channel();
        self.0
            .retry_waits
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(tx);
        self.0.notify_event();
        Box::pin(async move {
            let _ = rx.await;
        })
    }

    fn offer_notice(
        &self,
        notice: CommittedApprovalNotice,
        attempt: ApprovalTry,
    ) -> Pin<Box<dyn Future<Output = Result<ApprovalMacCall<NoticeAnswer>, CallFailure>> + Send>>
    {
        let inner = Arc::clone(&self.0);
        let is_recovery = attempt != ApprovalTry::New;
        let (_, destination, request_id) = notice.into_destination();
        let item = MacCallDeliveryKey::Notice(request_id, destination.session_id);
        let claimed_rounds = {
            let mut guard = inner.state.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(live) = guard.as_mut() else {
                return Box::pin(async { Err(CallFailure::NeverReached) });
            };
            match attempt.claim(&mut live.ledger, item.clone()) {
                Ok(()) => Ok(live.rounds.clone()),
                Err(MacCallSkip::FirstSaturation { .. } | MacCallSkip::Saturated) => {
                    inner.saw_saturation.store(true, Ordering::SeqCst);
                    if is_recovery {
                        inner
                            .saw_recovery_saturation_96
                            .store(true, Ordering::SeqCst);
                        inner.recovery_progress.fetch_add(1, Ordering::SeqCst);
                    }
                    inner.notify_event();
                    Err(ApprovalMacCallSkip::LedgerFull)
                }
                Err(MacCallSkip::KindNotAdvertised | MacCallSkip::AlreadyOffered) => {
                    Err(ApprovalMacCallSkip::NotNeeded)
                }
            }
        };
        let claimed_rounds = match claimed_rounds {
            Ok(rounds) => rounds,
            Err(skip) => return Box::pin(async move { Ok(ApprovalMacCall::Skipped(skip)) }),
        };
        let attempt_guard = TestAttempt {
            transport: Some(Arc::clone(&inner)),
            claimed_rounds,
            item: Some(item),
        };
        let (tx, rx) = oneshot::channel();
        {
            let mut queue = inner
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if queue.len() >= MAX_PENDING_TYPED_CALLS {
                drop(queue);
                inner.saw_typed_call_cap.store(true, Ordering::SeqCst);
                if is_recovery {
                    inner
                        .saw_recovery_typed_call_cap_64
                        .store(true, Ordering::SeqCst);
                    inner.recovery_progress.fetch_add(1, Ordering::SeqCst);
                }
                inner.notify_event();
                attempt_guard.finish(ApprovalAttemptEnd::Deferred);
                return Box::pin(async {
                    Ok(ApprovalMacCall::Skipped(ApprovalMacCallSkip::LedgerFull))
                });
            }
            queue.push(PendingMacCall::Notice { reply: tx });
        }
        if is_recovery {
            inner.recovery_progress.fetch_add(1, Ordering::SeqCst);
        }
        inner.notify_event();
        Box::pin(async move {
            let outcome = match rx.await {
                Ok(result) => result,
                Err(_) => Err(CallFailure::AnswerLost),
            };
            let end = match &outcome {
                Ok(ApprovalMacCall::Attempted(Ok(ApprovalNoticeReply::Received {}))) => {
                    ApprovalAttemptEnd::Done
                }
                _ => ApprovalAttemptEnd::Missed,
            };
            attempt_guard.finish(end);
            outcome
        })
    }

    fn select(
        &self,
        target: ApprovalHolderTarget,
        request_id: ApprovalRequestId,
        attempt: ApprovalTry,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<ApprovalMacCall<SelectedApprovalSocket>, CallFailure>>
                + Send,
        >,
    > {
        let inner = Arc::clone(&self.0);
        let is_recovery = attempt != ApprovalTry::New;
        let item = MacCallDeliveryKey::Ending(request_id.clone(), target.router_run.clone());
        let claimed_rounds = {
            let mut guard = inner.state.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(live) = guard.as_mut() else {
                return Box::pin(async { Err(CallFailure::NeverReached) });
            };
            match attempt.claim(&mut live.ledger, item.clone()) {
                Ok(()) => Ok(live.rounds.clone()),
                Err(MacCallSkip::FirstSaturation { .. } | MacCallSkip::Saturated) => {
                    inner.saw_saturation.store(true, Ordering::SeqCst);
                    if is_recovery {
                        inner
                            .saw_recovery_saturation_96
                            .store(true, Ordering::SeqCst);
                        inner.recovery_progress.fetch_add(1, Ordering::SeqCst);
                    }
                    inner.notify_event();
                    Err(ApprovalMacCallSkip::LedgerFull)
                }
                Err(MacCallSkip::KindNotAdvertised | MacCallSkip::AlreadyOffered) => {
                    Err(ApprovalMacCallSkip::NotNeeded)
                }
            }
        };
        let claimed_rounds = match claimed_rounds {
            Ok(rounds) => rounds,
            Err(skip) => return Box::pin(async move { Ok(ApprovalMacCall::Skipped(skip)) }),
        };
        let machine = inner.machine.clone();
        let machine_for_answer = inner.machine.clone();
        let send_inner = Arc::clone(&inner);
        let send_id = request_id;
        let send_target = target;
        let attempt_guard = TestAttempt {
            transport: Some(Arc::clone(&inner)),
            claimed_rounds,
            item: Some(item),
        };
        Box::pin(async move {
            let send = Box::new(move |_request: Box<DeliverEndingRequest>| {
                if send_inner
                    .settled_endings
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .contains(&send_id)
                {
                    return Box::pin(async { Ok(EndingSendOutcome::Settled) })
                        as Pin<
                            Box<dyn Future<Output = Result<EndingSendOutcome, CallFailure>> + Send>,
                        >;
                }
                let (tx, rx) = oneshot::channel();
                {
                    let mut queue = send_inner
                        .in_flight
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    if queue.len() >= MAX_PENDING_TYPED_CALLS {
                        drop(queue);
                        send_inner.saw_typed_call_cap.store(true, Ordering::SeqCst);
                        if is_recovery {
                            send_inner
                                .saw_recovery_typed_call_cap_64
                                .store(true, Ordering::SeqCst);
                            send_inner.recovery_progress.fetch_add(1, Ordering::SeqCst);
                        }
                        send_inner.notify_event();
                        return Box::pin(async { Ok(EndingSendOutcome::LedgerFull) })
                            as Pin<
                                Box<
                                    dyn Future<Output = Result<EndingSendOutcome, CallFailure>>
                                        + Send,
                                >,
                            >;
                    }
                    queue.push(PendingMacCall::Ending {
                        id: send_id,
                        target: send_target,
                        reply: tx,
                    });
                }
                if is_recovery {
                    send_inner.recovery_progress.fetch_add(1, Ordering::SeqCst);
                }
                send_inner.notify_event();
                Box::pin(async move {
                    match rx.await {
                        Ok(outcome) => outcome,
                        Err(_) => Err(CallFailure::AnswerLost),
                    }
                })
                    as Pin<Box<dyn Future<Output = Result<EndingSendOutcome, CallFailure>> + Send>>
            });
            let apply_answer =
                Box::new(move |apply: crate::ApplyEndingAnswer| apply(machine_for_answer));
            let finish = Box::new(move |outcome: ApprovalAttemptEnd| {
                attempt_guard.finish(outcome);
                Box::pin(async {}) as LinkCallCompletion
            });
            Ok(ApprovalMacCall::Attempted(SelectedApprovalSocket {
                finish,
                machine,
                ended: Box::pin(std::future::pending()),
                apply_answer,
                send,
            }))
        })
    }

    fn reclaim_mac_call(
        &self,
        _address: MacCallAddress,
        item: MacCallDeliveryKey,
    ) -> LinkCallCompletion {
        if let MacCallDeliveryKey::Ending(ref id, _) = item {
            self.0
                .settled_endings
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(id.clone());
        }
        let resume = {
            let mut guard = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard
                .as_mut()
                .is_some_and(|live| live.ledger.reclaim_settled(&item))
        };
        if resume {
            self.0.schedule_socket_recovery();
        }
        Box::pin(async {})
    }
}
