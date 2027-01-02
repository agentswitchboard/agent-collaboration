#[cfg(feature = "test-support")]
use crate::approval_round::FixtureMacDeliveryEvent;
use crate::{
    OrganizationApprovalTransactions,
    approval_dispatch::{
        ApprovalLinkApplication, HolderApplied, HolderCommand, HolderReply, refused,
        report_approval_failure,
    },
};
use approval_request_protocol::{
    DeliverEndingReply, DeliverEndingRequest, Ending, RaiseReply, RegisterRunReply, RouterRunId,
    RunRefusal, StopReply,
};
use central_link_protocol::{
    CentralCallReply, CentralLinkRpc, LinkCallRefusal, MacCallAddress, MacCallDeliveryKey,
    TypedCallResult,
    approval_rpc::{ApprovalHolderTarget, ApprovalNoticeTarget, ApprovalServiceTarget},
};
use central_storage::StoreFailure;
use collaboration_central_core::{
    CentralCallWork, LinkCallCompletion, TargetCheckedCentralCall, TypedCallCarrier,
    ValidatedMachineConnection,
};
use fleet_approvals::{
    ApprovalHolderAdmission, CommittedApprovalEffects, CommittedApprovalNotice,
    CommittedApprovalOffer, SettledApprovalMacCall,
};
use fleet_lent_transaction::CentralTransaction;
use fleet_rpc::{CallFailure, Envelope};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use futures_util::future::select;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
};

/// Why a Mac call was skipped locally without writing to the socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalMacCallSkip {
    /// The socket does not advertise this kind or already holds an attempt for the item.
    NotNeeded,
    /// The socket's Mac-call ledger is full (`MAX_SOCKET_MAC_CALL_ITEMS`); a freed place resumes recovery.
    LedgerFull,
}

/// A local admission skip or pre-write settlement is a normal outcome, separate from transport failure.
pub enum ApprovalMacCall<Attempt> {
    Skipped(ApprovalMacCallSkip),
    Settled,
    Attempted(Attempt),
}

/// Outcome of offering a committed ending on a selected physical socket.
pub enum EndingSendOutcome {
    Settled,
    LedgerFull,
    Replied(TypedCallResult<Envelope<ApprovalHolderTarget, DeliverEndingReply>>),
}

type EndingFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

type SendEnding = Box<
    dyn FnOnce(Box<DeliverEndingRequest>) -> EndingFuture<Result<EndingSendOutcome, CallFailure>>
        + Send,
>;

pub type ApplyEndingAnswer =
    Box<dyn FnOnce(ValidatedMachineConnection) -> LinkCallCompletion + Send>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalAttemptEnd {
    Done,
    Settled,
    Missed,
    Deferred,
}

pub struct SelectedApprovalSocket {
    pub finish: Box<dyn FnOnce(ApprovalAttemptEnd) -> LinkCallCompletion + Send>,
    pub machine: ValidatedMachineConnection,
    pub ended: LinkCallCompletion,
    pub apply_answer: Box<dyn FnOnce(ApplyEndingAnswer) -> LinkCallCompletion + Send>,
    pub send: SendEnding,
}

/// Select a physical socket once. Its send capability cannot route through a replacement.
pub trait ApprovalDeliveryTransport: Send + Sync {
    fn lease_runs(&self) -> Vec<ApprovalHolderTarget> {
        Vec::new()
    }

    fn send_lease(&self, _call: central_link_protocol::MacCall) -> LinkCallCompletion {
        Box::pin(async {})
    }
    fn schedule_lease(&self, _address: &MacCallAddress, _task: LinkCallCompletion) {
        tracing::error!("approval transport cannot schedule a lease");
    }
    fn wait_for_activation_retry(&self, _delay: std::time::Duration) -> LinkCallCompletion {
        Box::pin(std::future::pending())
    }
    fn rounds_for(
        &self,
        address: &MacCallAddress,
        first_key: Option<&MacCallDeliveryKey>,
    ) -> Option<Arc<crate::SocketApprovalRounds>>;
    fn rounds_for_machine(
        &self,
        machine: &ValidatedMachineConnection,
    ) -> Option<Arc<crate::SocketApprovalRounds>>;
    /// Ledger keys already offered (not `Missed`) at the start of a notice recovery pass
    /// so offering an evicted notice cannot cascade-evict and re-offer earlier `Done` notices.
    fn excluded_from_recovery_pass(
        &self,
        _machine: &ValidatedMachineConnection,
    ) -> Vec<MacCallDeliveryKey> {
        Vec::new()
    }
    fn wait_for_retry(&self) -> LinkCallCompletion;

    fn offer_notice(
        &self,
        notice: CommittedApprovalNotice,
        attempt: crate::ApprovalTry,
    ) -> EndingFuture<Result<ApprovalMacCall<crate::NoticeAnswer>, CallFailure>>;

    #[cfg(feature = "test-support")]
    fn fixture_mac_delivery_event(&self, _event: FixtureMacDeliveryEvent) -> LinkCallCompletion {
        Box::pin(async {})
    }

    #[cfg(feature = "test-support")]
    fn fixture_delivery_answer_applied(&self) -> LinkCallCompletion {
        Box::pin(async {})
    }

    fn select(
        &self,
        target: ApprovalHolderTarget,
        request_id: workspace_ids::ApprovalRequestId,
        attempt: crate::ApprovalTry,
    ) -> EndingFuture<Result<ApprovalMacCall<SelectedApprovalSocket>, CallFailure>>;

    fn reclaim_mac_call(
        &self,
        address: MacCallAddress,
        item: MacCallDeliveryKey,
    ) -> LinkCallCompletion;

    /// Each host prints it. Required, because a host without it would lose the line silently.
    fn observe(&self, observation: fleet_contracts::CentralObservation);
}

pub(crate) struct LiveLeaseRuns(pub Arc<dyn ApprovalDeliveryTransport>);

impl fleet_approvals::ApprovalRunCapabilities for LiveLeaseRuns {
    fn eligible_runs(&self) -> Vec<fleet_approvals::ApprovalHolderScope> {
        self.0
            .lease_runs()
            .into_iter()
            .map(|target| fleet_approvals::ApprovalHolderScope {
                organization_id: target.organization_id,
                run: fleet_approvals::ApprovalRun {
                    router_run: target.router_run,
                    enrollment: fleet_approvals::ApprovalEnrollment {
                        machine_id: target.machine_id,
                        enrollment_id: target.enrollment_id,
                    },
                },
            })
            .collect()
    }
    fn supports_lease(&self, scope: &fleet_approvals::ApprovalHolderScope) -> bool {
        self.eligible_runs().contains(scope)
    }
}

pub(crate) fn lease_call(
    delivery: fleet_approvals::ApprovalLeaseDelivery,
) -> central_link_protocol::MacCall {
    use fleet_approvals::ApprovalLeaseDelivery;
    let target = |scope: fleet_approvals::ApprovalHolderScope| ApprovalHolderTarget {
        organization_id: scope.organization_id,
        machine_id: scope.run.enrollment.machine_id,
        enrollment_id: scope.run.enrollment.enrollment_id,
        router_run: scope.run.router_run,
    };
    match delivery {
        ApprovalLeaseDelivery::Activate(scope, body) => {
            central_link_protocol::MacCall::ActivateApprovalLease(Envelope {
                target: target(scope),
                body,
            })
        }
        ApprovalLeaseDelivery::Clear(scope, body) => {
            central_link_protocol::MacCall::ClearApprovalLease(Envelope {
                target: target(scope),
                body,
            })
        }
    }
}

pub(crate) struct ApprovalDelivery<Transactions> {
    pub application: ApprovalLinkApplication<Transactions>,
    pub transport: Arc<dyn ApprovalDeliveryTransport>,
}

impl<Transactions> Clone for ApprovalDelivery<Transactions> {
    fn clone(&self) -> Self {
        Self {
            application: self.application.clone(),
            transport: self.transport.clone(),
        }
    }
}

impl<Transactions, Db> ApprovalDelivery<Transactions>
where
    Transactions: OrganizationApprovalTransactions,
    for<'connection> Transactions::Transaction<'connection>: CentralTransaction<Database = Db>,
    Db: Database,
    Db::Arguments: IntoArguments<Db>,
    String: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<String>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<i64>: Type<Db> + for<'row> Decode<'row, Db>,
    i64: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    for<'row> &'row str: ColumnIndex<Db::Row>,
{
    pub(crate) fn dispatch_holder<
        'call,
        R: CentralLinkRpc<Target = ApprovalServiceTarget> + 'static,
    >(
        &'call self,
        machine: &'call ValidatedMachineConnection,
        request: Envelope<R::Target, R::Request>,
        (claimed_run, carrier): (RouterRunId, &'call TypedCallCarrier),
        command: impl FnOnce(R::Request) -> HolderCommand + Send + 'static,
        wrap: impl FnOnce(ApprovalServiceTarget, HolderReply) -> Option<CentralCallReply>
        + Send
        + 'static,
    ) -> Pin<Box<dyn Future<Output = Result<CentralCallWork, StoreFailure>> + Send + 'call>> {
        Box::pin(async move {
            let target = ApprovalServiceTarget {
                organization_id: machine.organization_id().clone(),
            };
            let body = match TargetCheckedCentralCall::<R>::check(&target, request) {
                Ok(checked) => checked.into_body(),
                Err(reason) => return Ok(refused(reason)),
            };
            let command = command(body);
            let TypedCallCarrier::Approval {
                registered_run,
                recover_after_registration: recover_endings,
                ..
            } = carrier
            else {
                return Err(corrupt("typed_approval_call.physical_carrier"));
            };
            let run = match (&command, registered_run) {
                (HolderCommand::Register, None) => claimed_run,
                (_, Some(bound)) if *bound == claimed_run => bound.clone(),
                (
                    HolderCommand::Register
                    | HolderCommand::Raise(_)
                    | HolderCommand::Stop(_)
                    | HolderCommand::Ack(_)
                    | HolderCommand::Expire(_),
                    _,
                ) => {
                    let reply = match command {
                        HolderCommand::Register => {
                            HolderReply::Register(RegisterRunReply::RunNotRegistered {})
                        }
                        HolderCommand::Ack(_) => HolderReply::Ack(approval_request_protocol::ActivateApprovalLeaseAckReply::AuthorityRefused { refusal: RunRefusal::RunNotRegistered {} }),
                        HolderCommand::Expire(_) => HolderReply::Expire(approval_request_protocol::ExpireApprovalLeaseReply::WrongRun {}),
                        HolderCommand::Raise(_) => {
                            HolderReply::Raise(RaiseReply::AuthorityRefused {
                                refusal: RunRefusal::RunNotRegistered {},
                            })
                        }
                        HolderCommand::Stop(_) => HolderReply::Stop(StopReply::AuthorityRefused {
                            refusal: RunRefusal::RunNotRegistered {},
                        }),
                        HolderCommand::Recover { .. } | HolderCommand::DeliveryAnswer { .. } => {
                            return Err(corrupt("typed_approval_call.direction"));
                        }
                    };
                    return Ok(TypedCallResult::Answered {
                        reply: wrap(target, reply).ok_or(StoreFailure::Unavailable)?,
                    }
                    .into());
                }
                (HolderCommand::Recover { .. } | HolderCommand::DeliveryAnswer { .. }, _) => {
                    return Err(corrupt("typed_approval_call.direction"));
                }
            };
            let acknowledgement = if let HolderCommand::Ack(id) = &command {
                Some((id.clone(), run.clone()))
            } else {
                None
            };
            let applied = self
                .application
                .apply_holder_on(
                    machine.clone(),
                    run.clone(),
                    command,
                    Some(LiveLeaseRuns(self.transport.clone())),
                )
                .await;
            match applied {
                Ok(HolderApplied::Answer {
                    reply,
                    offers,
                    publication_failure,
                }) => {
                    if let Some(key)=acknowledgement
                        && matches!(&reply, HolderReply::Ack(approval_request_protocol::ActivateApprovalLeaseAckReply::Armed {} | approval_request_protocol::ActivateApprovalLeaseAckReply::AlreadyEnded {}))
                        && let Some(socket)=self.transport.rounds_for_machine(machine)
                    {
                        socket.settle_activation(key);
                    }
                    let reply = wrap(target, reply).ok_or(StoreFailure::AnswerLost)?;
                    let registration = if *recover_endings {
                        recover_after_registration(&reply, machine, run)
                    } else {
                        None
                    };
                    Ok(CentralCallWork {
                        machine_change_notices: Vec::new(),
                        result: match publication_failure {
                            None => Ok(TypedCallResult::Answered { reply }),
                            Some(reason) => Err(StoreFailure::AlarmUnpublishable { reason }),
                        },
                        committed_delivery: self.after_reply(offers, None),
                        mail_backlog_ready: None,
                        completion: self
                            .after_reply(CommittedApprovalEffects::default(), registration),
                    })
                }
                Ok(HolderApplied::AuthorityLapsed(cause)) => {
                    Ok(refused(LinkCallRefusal::AuthorityLapsed { cause }))
                }
                Err(failure) => report_approval_failure(failure),
            }
        })
    }

    pub fn after_reply(
        &self,
        offers: CommittedApprovalEffects,
        registration: Option<(ValidatedMachineConnection, RouterRunId)>,
    ) -> Option<LinkCallCompletion> {
        if offers.is_empty() && registration.is_none() {
            return None;
        }
        let delivery = self.clone();
        Some(Box::pin(async move {
            delivery.offer_all(offers).await;
            if let Some((machine, run)) = registration {
                delivery.recover_round(machine, Some(run), false).await;
            }
        }))
    }

    pub(crate) async fn offer_one(
        &self,
        offer: CommittedApprovalOffer,
        attempt: crate::ApprovalTry,
    ) -> crate::approval_round_offers::OfferOutcome {
        use crate::approval_round_offers::OfferOutcome;
        let holder = offer.holder_address();
        let target = ApprovalHolderTarget {
            organization_id: holder.organization_id.clone(),
            machine_id: holder.run.enrollment.machine_id.clone(),
            enrollment_id: holder.run.enrollment.enrollment_id.clone(),
            router_run: holder.run.router_run.clone(),
        };
        let run = target.router_run.clone();
        let selected = match self
            .transport
            .select(target.clone(), offer.request_id().clone(), attempt)
            .await
        {
            Ok(ApprovalMacCall::Attempted(selected)) => selected,
            Ok(ApprovalMacCall::Skipped(ApprovalMacCallSkip::LedgerFull)) => {
                return OfferOutcome::LedgerFull;
            }
            Ok(ApprovalMacCall::Skipped(ApprovalMacCallSkip::NotNeeded)) => {
                return OfferOutcome::NotNeeded;
            }
            Ok(ApprovalMacCall::Settled) => return OfferOutcome::Done,
            Err(failure) => {
                self.transport.observe(attempt.missed_observation(
                    offer.request_id().clone(),
                    fleet_contracts::ApprovalOfferKind::Ending,
                    fleet_contracts::ApprovalOfferStage::Claim,
                    crate::approval_round::call_failure_miss_cause(failure),
                    true,
                ));
                return OfferOutcome::Retry;
            }
        };
        let admission = ApprovalHolderAdmission::for_connection(&selected.machine, run.clone());
        let request = match offer.take_for_holder(&admission) {
            Ok(request) => request,
            Err(failure) => {
                tracing::error!(?failure, "approval ending selected a different holder");
                return OfferOutcome::Done;
            }
        };
        let answer = match (selected.send)(request.clone()).await {
            Ok(EndingSendOutcome::Settled) => {
                (selected.finish)(ApprovalAttemptEnd::Settled).await;
                return OfferOutcome::Done;
            }
            Ok(EndingSendOutcome::LedgerFull) => {
                (selected.finish)(ApprovalAttemptEnd::Deferred).await;
                return OfferOutcome::LedgerFull;
            }
            Ok(EndingSendOutcome::Replied(TypedCallResult::Answered { reply })) => reply.body,
            Ok(EndingSendOutcome::Replied(TypedCallResult::Refused {
                reason:
                    reason @ (LinkCallRefusal::UnknownCall
                    | LinkCallRefusal::WrongTarget
                    | LinkCallRefusal::NotPermitted
                    | LinkCallRefusal::SessionProofNotAccepted
                    | LinkCallRefusal::CentralFault
                    | LinkCallRefusal::AuthorityLapsed { .. }),
            })) => {
                self.transport.observe(attempt.missed_observation(
                    request.request_id().clone(),
                    fleet_contracts::ApprovalOfferKind::Ending,
                    fleet_contracts::ApprovalOfferStage::Reply,
                    crate::approval_round::refusal_miss_cause(reason),
                    false,
                ));
                (selected.finish)(ApprovalAttemptEnd::Missed).await;
                return OfferOutcome::Done;
            }
            Err(
                failure @ (CallFailure::NeverReached
                | CallFailure::VocabularyTooOld
                | CallFailure::AnswerLost),
            ) => {
                let stage = match failure {
                    CallFailure::NeverReached | CallFailure::VocabularyTooOld => {
                        fleet_contracts::ApprovalOfferStage::Write
                    }
                    CallFailure::AnswerLost => fleet_contracts::ApprovalOfferStage::Reply,
                };
                self.transport.observe(attempt.missed_observation(
                    request.request_id().clone(),
                    fleet_contracts::ApprovalOfferKind::Ending,
                    stage,
                    crate::approval_round::call_failure_miss_cause(failure),
                    true,
                ));
                (selected.finish)(ApprovalAttemptEnd::Missed).await;
                return OfferOutcome::Retry;
            }
        };
        let delivery = self.clone();
        let request_id = request.request_id().clone();
        let saved = Arc::new(Mutex::new(None));
        let result = saved.clone();
        let apply_answer = (selected.apply_answer)(Box::new(move |current| {
            Box::pin(async move {
                let committed = delivery
                    .apply_correlated_answer(current, target, request, answer)
                    .await;
                *result.lock().unwrap_or_else(PoisonError::into_inner) = committed;
            })
        }));
        let _ = select(selected.ended, apply_answer).await;
        let committed = saved.lock().unwrap_or_else(PoisonError::into_inner).take();
        let retry = committed.is_some() && matches!(answer, DeliverEndingReply::HolderNotReady {});
        let committed_saved = committed.is_some();
        let outcome = if let Some(retired) = committed {
            self.reclaim_settled(retired).await;
            match answer {
                DeliverEndingReply::HolderNotReady {} | DeliverEndingReply::StopOwed {} => {
                    ApprovalAttemptEnd::Missed
                }
                DeliverEndingReply::Received {}
                | DeliverEndingReply::NotHeld {}
                | DeliverEndingReply::EndingDiffers {} => ApprovalAttemptEnd::Done,
            }
        } else {
            ApprovalAttemptEnd::Missed
        };
        if outcome == ApprovalAttemptEnd::Missed {
            let (stage, cause) = if committed_saved {
                let cause = match answer {
                    DeliverEndingReply::HolderNotReady {} => {
                        fleet_contracts::ApprovalOfferMissCause::HolderNotReady
                    }
                    DeliverEndingReply::StopOwed {} => {
                        fleet_contracts::ApprovalOfferMissCause::StopOwed
                    }
                    DeliverEndingReply::Received {}
                    | DeliverEndingReply::NotHeld {}
                    | DeliverEndingReply::EndingDiffers {} => {
                        fleet_contracts::ApprovalOfferMissCause::SaveUnconfirmed
                    }
                };
                (fleet_contracts::ApprovalOfferStage::Reply, cause)
            } else {
                (
                    fleet_contracts::ApprovalOfferStage::Save,
                    fleet_contracts::ApprovalOfferMissCause::SaveUnconfirmed,
                )
            };
            self.transport.observe(attempt.missed_observation(
                request_id,
                fleet_contracts::ApprovalOfferKind::Ending,
                stage,
                cause,
                retry,
            ));
        }
        (selected.finish)(outcome).await;
        if retry {
            OfferOutcome::Retry
        } else {
            OfferOutcome::Done
        }
    }

    async fn apply_correlated_answer(
        &self,
        machine: ValidatedMachineConnection,
        target: ApprovalHolderTarget,
        request: Box<DeliverEndingRequest>,
        answer: DeliverEndingReply,
    ) -> Option<Vec<SettledApprovalMacCall>> {
        if matches!(answer, DeliverEndingReply::EndingDiffers {}) {
            let ending = match request.clone().into_ending() {
                Ending::Decided { .. } => fleet_contracts::ApprovalEndingKind::Decided,
                Ending::Cancelled { .. } => fleet_contracts::ApprovalEndingKind::Cancelled,
                Ending::TimedOut {} => fleet_contracts::ApprovalEndingKind::TimedOut,
            };
            self.transport
                .observe(fleet_contracts::CentralObservation::ApprovalDeliveryFault {
                    request_id: request.request_id().clone(),
                    fault: fleet_contracts::ApprovalDeliveryFaultKind::ConflictingEnding { ending },
                });
        }
        // The caller retains the admission turn and the socket claim through reconciliation.
        for save in 1..=2_u8 {
            let applied = self
                .application
                .apply_holder(
                    machine.clone(),
                    target.router_run.clone(),
                    HolderCommand::DeliveryAnswer {
                        request: request.clone(),
                        reply: answer,
                    },
                )
                .await;
            match applied {
                Ok(HolderApplied::Answer {
                    reply: HolderReply::DeliveryAnswer,
                    offers,
                    ..
                }) => {
                    #[cfg(feature = "test-support")]
                    self.transport.fixture_delivery_answer_applied().await;
                    return Some(offers.settled_mac_calls);
                }
                Ok(HolderApplied::AuthorityLapsed(cause)) => {
                    tracing::debug!(?cause, "approval ending answer lost link authority");
                    return None;
                }
                Ok(HolderApplied::Answer { .. }) => {
                    tracing::error!("approval ending application returned the wrong reply");
                    return None;
                }
                Err(failure) => {
                    self.transport.observe(
                        fleet_contracts::CentralObservation::ApprovalDeliveryFault {
                            request_id: request.request_id().clone(),
                            fault: fleet_contracts::ApprovalDeliveryFaultKind::SaveFailed {
                                attempt: save,
                                cause: crate::approval_round::answer_save_cause(failure),
                            },
                        },
                    );
                    match self.ending_is_owed(&target, request.request_id()).await {
                        Ok(true) => continue,
                        Ok(false) => {
                            return Some(vec![SettledApprovalMacCall::Ending {
                                holder: ApprovalHolderAdmission::for_connection(
                                    &machine,
                                    target.router_run,
                                )
                                .holder_scope()
                                .clone(),
                                request_id: request.request_id().clone(),
                            }]);
                        }
                        Err(error) => {
                            self.transport.observe(
                                fleet_contracts::CentralObservation::ApprovalDeliveryFault {
                                    request_id: request.request_id().clone(),
                                    fault:
                                        fleet_contracts::ApprovalDeliveryFaultKind::ReconcileFailed {
                                            cause: error,
                                        },
                                },
                            );
                            return None;
                        }
                    }
                }
            }
        }
        None
    }
}

pub(crate) fn recover_after_registration(
    reply: &central_link_protocol::CentralCallReply,
    machine: &ValidatedMachineConnection,
    run: RouterRunId,
) -> Option<(ValidatedMachineConnection, RouterRunId)> {
    if matches!(reply, central_link_protocol::CentralCallReply::RegisterRun(answer)
        if matches!(answer.body, RegisterRunReply::Registered {}))
    {
        Some((machine.clone(), run))
    } else {
        None
    }
}

#[path = "approval_reclamation.rs"]
mod approval_reclamation;
