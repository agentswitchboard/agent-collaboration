//! Transport and store-seeding harness for `approval_saturation_hegel_test.rs`.

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use approval_request_protocol::{
    ApprovalOffer, DeliverEndingReply, DeliverEndingRequest, Label, OfferedOption, OfferedOptionId,
    OfferedOptions, OptionEffect, OptionLifetime, ProviderHolder, Raise, RouterRunId, Title,
};
use central_link_protocol::{
    HandledMacCalls, MAX_PENDING_TYPED_CALLS, MacCallAddress, MacCallDeliveryKey, MacCallKind,
    MacCallSkip, SocketMacCallState, TypedCallResult,
    approval_rpc::{ApprovalHolderTarget, ApprovalNoticeReply},
};
use collaboration_central_core::{LinkCallCompletion, ValidatedMachineConnection};
use fleet_approvals::{
    ActorApprovalSessionFacts, ApprovalApplyingStore, ApprovalEnrollment, ApprovalHolderAdmission,
    ApprovalSession, CommittedApprovalNotice,
};
use fleet_rpc::{CallFailure, Envelope};
use tokio::sync::{Notify, oneshot};
use workspace_ids::{ApprovalRequestId, CentralSessionId};

use crate::{
    ApprovalAlarmPublication, ApprovalAttemptEnd, ApprovalDeliveryTransport, ApprovalMacCall,
    ApprovalMacCallSkip, ApprovalTransactionFailure, ApprovalTransactionFuture, ApprovalTry,
    CommittedApprovalApply, EndingSendOutcome, NoticeAnswer, OrganizationApprovalTransactions,
    SelectedApprovalSocket, SocketApprovalRounds,
    approval_delivery::ApprovalDelivery,
    approval_dispatch::{ApprovalApplyingClock, ApprovalApplyingIds},
    composition_test_store::{CompositionStore, CountingIds, TestLoan},
};

pub(super) struct FaultyStoreTx {
    store: Arc<CompositionStore>,
    calls: AtomicUsize,
    fail_on_call: AtomicUsize,
    pub(super) saw_read_failure: AtomicBool,
}

impl FaultyStoreTx {
    pub(super) fn no_fault(store: Arc<CompositionStore>) -> Self {
        Self {
            store,
            calls: AtomicUsize::new(0),
            fail_on_call: AtomicUsize::new(0),
            saw_read_failure: AtomicBool::new(false),
        }
    }

    pub(super) fn arm_single_failure(&self, on_call: usize) {
        self.calls.store(0, Ordering::SeqCst);
        self.fail_on_call.store(on_call, Ordering::SeqCst);
    }

    pub(super) fn disarm_failure(&self) {
        self.fail_on_call.store(0, Ordering::SeqCst);
    }
}

impl OrganizationApprovalTransactions for FaultyStoreTx {
    type Transaction<'connection> = TestLoan;

    fn apply_approval<Output: Send + 'static>(
        &self,
        _organization: fleet_identity_protocol::OrganizationId,
        _alarm: ApprovalAlarmPublication,
        apply: impl for<'loan, 'connection> FnOnce(
            &'loan mut Self::Transaction<'connection>,
        ) -> ApprovalTransactionFuture<'loan, Output>
        + Send
        + 'static,
    ) -> impl Future<Output = Result<CommittedApprovalApply<Output>, ApprovalTransactionFailure>> + Send
    {
        let store = Arc::clone(&self.store);
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let target = self.fail_on_call.load(Ordering::SeqCst);
        let should_fail = target != 0
            && call == target
            && self
                .fail_on_call
                .compare_exchange(target, 0, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok();
        if should_fail {
            self.saw_read_failure.store(true, Ordering::SeqCst);
        }
        async move {
            if should_fail {
                return Err(ApprovalTransactionFailure::Store(
                    central_storage::StoreFailure::Unavailable,
                ));
            }
            let mut loan = store.loan().await;
            let output = apply(&mut loan)
                .await
                .map_err(ApprovalTransactionFailure::RolledBack)?;
            loan.commit().await;
            Ok(CommittedApprovalApply {
                output,
                publication_failure: None,
            })
        }
    }
}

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
    events: Arc<Notify>,
    pub(super) delivery: OnceLock<ApprovalDelivery<FaultyStoreTx>>,
    pub(super) saw_saturation: AtomicBool,
    pub(super) saw_typed_call_cap: AtomicBool,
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
            events: Arc::new(Notify::new()),
            delivery: OnceLock::new(),
            saw_saturation: AtomicBool::new(false),
            saw_typed_call_cap: AtomicBool::new(false),
            saw_deferred_recovery: AtomicBool::new(false),
        }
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
                inner.notify_event();
                attempt_guard.finish(ApprovalAttemptEnd::Deferred);
                return Box::pin(async {
                    Ok(ApprovalMacCall::Skipped(ApprovalMacCallSkip::LedgerFull))
                });
            }
            queue.push(PendingMacCall::Notice { reply: tx });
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

pub(super) struct SeedBurstLoan<'a> {
    pub(super) loan: &'a mut crate::composition_test_store::TestLoan,
    pub(super) machine: ValidatedMachineConnection,
    pub(super) run: RouterRunId,
    pub(super) ending_session: CentralSessionId,
    pub(super) notice_session: CentralSessionId,
    pub(super) ending_count: usize,
    pub(super) notice_count: usize,
}

impl<'a> fleet_approvals::ApprovalCommitOwner<Vec<ApprovalRequestId>> for SeedBurstLoan<'a> {
    type Error = fleet_approvals::ApprovalApplyFailure;
    type Commit = Pin<
        Box<
            dyn Future<
                    Output = Result<Vec<ApprovalRequestId>, fleet_approvals::ApprovalApplyFailure>,
                > + 'a,
        >,
    >;

    fn apply_and_commit(self, scope: fleet_approvals::ApprovalCommitScope) -> Self::Commit {
        Box::pin(async move {
            let ids = CountingIds::default();
            let clock =
                ApprovalApplyingClock(fleet_runtime_ports::SyncTime::from_unix_millis(3_000));
            let mut row_ids = ApprovalApplyingIds(&ids);
            let mut store = ApprovalApplyingStore::new(
                &scope,
                self.loan,
                &ActorApprovalSessionFacts,
                &clock,
                &mut row_ids,
            );
            let holder = ApprovalHolderAdmission::for_connection(&self.machine, self.run.clone());
            let mut expected = Vec::with_capacity(self.ending_count);
            for ordinal in 1..=u16::try_from(self.ending_count).unwrap() {
                let req_id: ApprovalRequestId =
                    format!("019ac19f-aa00-7000-8000-00000003{ordinal:04x}")
                        .parse()
                        .unwrap();
                expected.push(req_id.clone());
                let raise = small_raise(req_id, &self.ending_session, &self.run, "Burst ending");
                let _ = store.raise_from_holder(&holder, Box::new(raise)).await?;
            }
            for ordinal in 1..=u16::try_from(self.notice_count).unwrap() {
                let req_id: ApprovalRequestId =
                    format!("019ac19f-aa00-7000-8000-00000004{ordinal:04x}")
                        .parse()
                        .unwrap();
                let raise = small_raise(
                    req_id,
                    &self.notice_session,
                    &self.run,
                    "Interleaved notice",
                );
                let _ = store.raise_from_holder(&holder, Box::new(raise)).await?;
            }
            let _ = store.finish_effects();
            Ok(expected)
        })
    }
}

fn small_raise(
    request_id: ApprovalRequestId,
    session_id: &CentralSessionId,
    run: &RouterRunId,
    title: &str,
) -> Raise {
    Raise::ProviderApproval {
        request_id,
        holder: ProviderHolder {
            session_id: session_id.clone(),
            router_run: run.clone(),
        },
        offer: ApprovalOffer::new(
            Title::new(title).unwrap(),
            None,
            None,
            OfferedOptions::new(vec![OfferedOption {
                id: OfferedOptionId::new(1).unwrap(),
                label: Label::new("Allow").unwrap(),
                effect: OptionEffect::Allow,
                lasts: OptionLifetime::ThisRequest {},
            }])
            .unwrap(),
        )
        .unwrap(),
    }
}

pub(super) struct EndSessionLoan<'a> {
    pub(super) loan: &'a mut crate::composition_test_store::TestLoan,
    pub(super) machine: ValidatedMachineConnection,
    pub(super) ending_session: CentralSessionId,
}

impl<'a> fleet_approvals::ApprovalCommitOwner<fleet_approvals::PendingApprovalEffects>
    for EndSessionLoan<'a>
{
    type Error = fleet_approvals::ApprovalApplyFailure;
    type Commit = Pin<
        Box<
            dyn Future<
                    Output = Result<
                        fleet_approvals::PendingApprovalEffects,
                        fleet_approvals::ApprovalApplyFailure,
                    >,
                > + 'a,
        >,
    >;

    fn apply_and_commit(self, scope: fleet_approvals::ApprovalCommitScope) -> Self::Commit {
        Box::pin(async move {
            let ids = CountingIds::default();
            let clock =
                ApprovalApplyingClock(fleet_runtime_ports::SyncTime::from_unix_millis(4_000));
            let mut row_ids = ApprovalApplyingIds(&ids);
            let mut store = ApprovalApplyingStore::new(
                &scope,
                self.loan,
                &ActorApprovalSessionFacts,
                &clock,
                &mut row_ids,
            );
            let session = ApprovalSession {
                enrollment: ApprovalEnrollment {
                    machine_id: self.machine.machine_id().clone(),
                    enrollment_id: self.machine.enrollment_id().clone(),
                },
                session_id: self.ending_session,
            };
            let _ = store
                .end_approval_session(self.machine.organization_id(), &session)
                .await?;
            Ok(store.finish_effects())
        })
    }
}
