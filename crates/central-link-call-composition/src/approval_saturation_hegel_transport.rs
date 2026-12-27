//! Transport and store-seeding harness for `approval_saturation_hegel_test.rs`.

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use approval_request_protocol::{
    ApprovalOffer, DeliverEndingReply, DeliverEndingRequest, Label, OfferedOption, OfferedOptionId,
    OfferedOptions, OptionEffect, OptionLifetime, ProviderHolder, Raise, RouterRunId, Title,
};
use central_link_protocol::{
    HandledMacCalls, MacCallAddress, MacCallDeliveryKey, MacCallKind, MacCallSkip,
    SocketMacCallState, TypedCallResult,
    approval_rpc::{ApprovalHolderTarget, ApprovalNoticeReply},
};
use collaboration_central_core::{LinkCallCompletion, ValidatedMachineConnection};
use fleet_approvals::{
    ActorApprovalSessionFacts, ApprovalApplyingStore, ApprovalEnrollment, ApprovalHolderAdmission,
    ApprovalSession, CommittedApprovalNotice,
};
use fleet_rpc::{CallFailure, Envelope};
use tokio::sync::oneshot;
use workspace_ids::{ApprovalRequestId, CentralSessionId};

use super::super::paged_recovery_tests::StoreTx;
use crate::{
    ApprovalAttemptEnd, ApprovalDeliveryTransport, ApprovalMacCall, ApprovalMacCallSkip,
    ApprovalTry, EndingSendOutcome, NoticeAnswer, SelectedApprovalSocket, SocketApprovalRounds,
    approval_delivery::ApprovalDelivery,
    approval_dispatch::{ApprovalApplyingClock, ApprovalApplyingIds},
    composition_test_store::CountingIds,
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

pub(super) struct HegelLedgerTransport {
    machine: ValidatedMachineConnection,
    run: RouterRunId,
    state: Mutex<Option<LiveSocket>>,
    in_flight: Mutex<Vec<PendingMacCall>>,
    pub(super) delivery: OnceLock<ApprovalDelivery<StoreTx>>,
    pub(super) saw_saturation: AtomicBool,
    pub(super) saw_deferred_recovery: AtomicBool,
}

impl HegelLedgerTransport {
    pub(super) fn new(machine: ValidatedMachineConnection, run: RouterRunId) -> Self {
        Self {
            machine,
            run,
            state: Mutex::new(Some(LiveSocket::open())),
            in_flight: Mutex::new(Vec::new()),
            delivery: OnceLock::new(),
            saw_saturation: AtomicBool::new(false),
            saw_deferred_recovery: AtomicBool::new(false),
        }
    }

    pub(super) fn current_rounds(&self) -> Option<Arc<SocketApprovalRounds>> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|live| live.rounds.clone())
    }

    pub(super) fn drop_socket(&self) -> Option<Arc<SocketApprovalRounds>> {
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
        previous
    }

    pub(super) fn reconnect(&self) -> Arc<SocketApprovalRounds> {
        let fresh = LiveSocket::open();
        let rounds = fresh.rounds.clone();
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = Some(fresh);
        rounds
    }

    fn maybe_resume_recovery(&self) -> Option<LinkCallCompletion> {
        let rounds = self.current_rounds()?;
        if rounds.mark_recovery_due_if_active(Some(self.run.clone()), true) {
            self.saw_deferred_recovery.store(true, Ordering::SeqCst);
            return None;
        }
        let delivery = self.delivery.get()?.clone();
        Some(delivery.recover_round(self.machine.clone(), Some(self.run.clone()), true))
    }

    pub(super) fn answer_random(&self, pick: usize) -> Option<ApprovalRequestId> {
        let mut queue = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if queue.is_empty() {
            return None;
        }
        let index = pick % queue.len();
        let call = queue.swap_remove(index);
        drop(queue);
        match call {
            PendingMacCall::Ending { id, target, reply } => {
                let _ = reply.send(Ok(EndingSendOutcome::Replied(TypedCallResult::Answered {
                    reply: Envelope {
                        target,
                        body: DeliverEndingReply::Received {},
                    },
                })));
                Some(id)
            }
            PendingMacCall::Notice { reply } => {
                let _ = reply.send(Ok(ApprovalMacCall::Attempted(Ok(
                    ApprovalNoticeReply::Received {},
                ))));
                None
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
        Box::pin(tokio::task::yield_now())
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
        let (tx, rx) = oneshot::channel();
        inner
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(PendingMacCall::Notice { reply: tx });
        Box::pin(async move {
            let outcome = match rx.await {
                Ok(result) => result,
                Err(_) => Err(CallFailure::AnswerLost),
            };
            let resume = {
                let mut guard = inner.state.lock().unwrap_or_else(PoisonError::into_inner);
                guard.as_mut().is_some_and(|live| {
                    Arc::ptr_eq(&live.rounds, &claimed_rounds)
                        && match &outcome {
                            Ok(ApprovalMacCall::Attempted(Ok(
                                ApprovalNoticeReply::Received {},
                            ))) => live.ledger.finish_done(&item),
                            _ => live.ledger.finish(&item),
                        }
                })
            };
            if resume && let Some(recovery) = inner.maybe_resume_recovery() {
                recovery.await;
            }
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
        let finish_inner = Arc::clone(&inner);
        Box::pin(async move {
            let send = Box::new(move |_request: Box<DeliverEndingRequest>| {
                let (tx, rx) = oneshot::channel();
                send_inner
                    .in_flight
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(PendingMacCall::Ending {
                        id: send_id,
                        target: send_target,
                        reply: tx,
                    });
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
                Box::pin(async move {
                    let resume = {
                        let mut guard = finish_inner
                            .state
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        guard.as_mut().is_some_and(|live| {
                            Arc::ptr_eq(&live.rounds, &claimed_rounds)
                                && match outcome {
                                    ApprovalAttemptEnd::Done => live.ledger.finish_done(&item),
                                    ApprovalAttemptEnd::Settled => {
                                        live.ledger.finish_settled(&item)
                                    }
                                    ApprovalAttemptEnd::Missed => live.ledger.finish(&item),
                                }
                        })
                    };
                    if resume && let Some(recovery) = finish_inner.maybe_resume_recovery() {
                        recovery.await;
                    }
                }) as LinkCallCompletion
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
        let resume = {
            let mut guard = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard
                .as_mut()
                .is_some_and(|live| live.ledger.reclaim_settled(&item))
        };
        if resume && let Some(recovery) = self.0.maybe_resume_recovery() {
            return recovery;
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
