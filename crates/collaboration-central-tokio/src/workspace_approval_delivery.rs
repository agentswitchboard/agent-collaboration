use super::TokioWorkspaceStores;
use crate::{
    machine_call_queue::{EnqueueApprovalError, MacCallSender, PendingApprovalOutcome},
    machine_push_registry::MachinePushRegistry,
    object_storage::ObjectStorage,
};
use central_link_call_composition::{
    ApprovalAttemptEnd, ApprovalDeliveryTransport, ApprovalMacCall, ApprovalMacCallSkip,
    ApprovalTry, EndingSendOutcome, SelectedApprovalSocket, SocketApprovalRounds,
};
use central_link_protocol::{
    FreshCorrelationId, MacCallAddress, MacCallDeliveryKey, MacCallSkip, MacLinkRpc,
    TypedCallResult,
    approval_rpc::{
        ApprovalHolderTarget, ApprovalNoticeRpc, ApprovalNoticeTarget, DeliverEndingRpc,
    },
};
use collaboration_central_core::{
    CommittedSessionAdmissionApproval, LinkCallCompletion, MachineLinkRequestAuthority,
    TYPED_LINK_CALL_TIMEOUT, WorkspaceRuntime, finish_mac_call,
};
use fleet_rpc::{CallFailure, Envelope};
use router_clock::RuntimeClock;
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, OnceLock, Weak},
};

type Runtime = WorkspaceRuntime<ObjectStorage, TokioWorkspaceStores>;

async fn push_session_admission_approved(
    approval: CommittedSessionAdmissionApproval,
    registry: MachinePushRegistry,
    clock: Arc<dyn RuntimeClock>,
) {
    let organization = approval.organization_id.clone();
    let call = approval.into_mac_call();
    let address = MacCallAddress::from(&call);
    let correlation = FreshCorrelationId::mint_at(clock.now().unix_millis());
    let deadline = clock.monotonic_now().after(TYPED_LINK_CALL_TIMEOUT);
    if let Ok(pending) = registry.queue_call(&organization, correlation, call, address, deadline) {
        let _ = pending.wait(clock.as_ref()).await;
    }
}

#[derive(Clone, Default)]
pub(super) struct ApprovalDeadlineTasks {
    tasks: tokio_util::task::TaskTracker,
    stop: tokio_util::sync::CancellationToken,
}

impl ApprovalDeadlineTasks {
    pub(super) fn schedule(&self, completion: collaboration_central_core::LinkCallCompletion) {
        let stop = self.stop.clone();
        self.tasks.spawn(async move {
            tokio::select! {
                biased;
                () = stop.cancelled() => {}
                () = completion => {}
            }
        });
    }

    pub(super) fn session_admission_approval_observer(
        &self,
        registry: MachinePushRegistry,
        clock: Arc<dyn RuntimeClock>,
    ) -> Arc<dyn Fn(CommittedSessionAdmissionApproval) + Send + Sync> {
        let tasks = self.clone();
        Arc::new(move |approval| {
            tasks.schedule(Box::pin(push_session_admission_approved(
                approval,
                registry.clone(),
                clock.clone(),
            )));
        })
    }

    #[cfg(feature = "test-support")]
    pub(super) fn tracked(&self) -> bool {
        !self.tasks.is_empty()
    }

    pub(super) async fn close(&self) {
        self.stop.cancel();
        self.tasks.close();
        self.tasks.wait().await;
    }
}

pub(crate) struct NativeApprovalDelivery {
    registry: MachinePushRegistry,
    clock: Arc<dyn RuntimeClock>,
    runtime: OnceLock<Weak<Runtime>>,
}

impl NativeApprovalDelivery {
    pub(crate) fn new(registry: MachinePushRegistry, clock: Arc<dyn RuntimeClock>) -> Self {
        Self {
            registry,
            clock,
            runtime: OnceLock::new(),
        }
    }

    pub(super) fn install_runtime(&self, runtime: &Arc<Runtime>) {
        let _ = self.runtime.set(Arc::downgrade(runtime));
    }
}

impl ApprovalDeliveryTransport for NativeApprovalDelivery {
    fn lease_runs(&self) -> Vec<ApprovalHolderTarget> {
        self.registry.lease_runs()
    }

    fn schedule_lease(&self, address: &MacCallAddress, task: LinkCallCompletion) {
        let Some(org) = address.organization_id() else {
            return;
        };
        if let Ok((_, _, ended)) = self.registry.select_delivery_socket(org, address) {
            self.registry.spawn_socket_completion(ended, task);
        } else {
            tracing::warn!("lease socket unavailable during scheduling");
        }
    }

    fn wait_for_activation_retry(&self, delay: std::time::Duration) -> LinkCallCompletion {
        let clock = self.clock.clone();
        let due = clock.monotonic_now().after(delay);
        Box::pin(async move { clock.sleep_until(due).await })
    }

    fn send_lease(&self, call: central_link_protocol::MacCall) -> LinkCallCompletion {
        let registry = self.registry.clone();
        let clock = self.clock.clone();
        Box::pin(async move {
            let address = MacCallAddress::from(&call);
            let Some(org) = address.organization_id().cloned() else {
                return;
            };
            let correlation = FreshCorrelationId::mint_at(clock.now().unix_millis());
            let deadline = clock.monotonic_now().after(TYPED_LINK_CALL_TIMEOUT);
            let answer = match registry.queue_call(&org, correlation, call, address, deadline) {
                Ok(pending) => pending.wait(clock.as_ref()).await,
                Err(_) => {
                    tracing::warn!("could not enqueue approval lease call");
                    return;
                }
            };
            let accepted = matches!(&answer, Ok(TypedCallResult::Answered {reply:central_link_protocol::MacCallReply::ActivateApprovalLease(envelope)}) if envelope.body == central_link_protocol::approval_rpc::ActivateApprovalLeaseReply::Accepted {})
                || matches!(&answer, Ok(TypedCallResult::Answered {reply:central_link_protocol::MacCallReply::ClearApprovalLease(envelope)}) if envelope.body == central_link_protocol::approval_rpc::ClearApprovalLeaseReply::Cleared {});
            if !accepted {
                tracing::warn!("approval lease call was lost, refused or holder not ready");
            }
        })
    }

    fn rounds_for(
        &self,
        address: &MacCallAddress,
        first_key: Option<&MacCallDeliveryKey>,
    ) -> Option<Arc<SocketApprovalRounds>> {
        let (_, socket, _) = self
            .registry
            .select_delivery_socket(address.organization_id()?, address)
            .ok()?;
        socket.approval_rounds(first_key)
    }

    fn rounds_for_machine(
        &self,
        machine: &collaboration_central_core::ValidatedMachineConnection,
    ) -> Option<Arc<SocketApprovalRounds>> {
        self.registry.approval_rounds_for_machine(machine)
    }

    fn excluded_from_recovery_pass(
        &self,
        machine: &collaboration_central_core::ValidatedMachineConnection,
    ) -> Vec<MacCallDeliveryKey> {
        self.registry.excluded_from_recovery_pass(machine)
    }

    fn wait_for_retry(&self) -> LinkCallCompletion {
        let clock = self.clock.clone();
        let due = clock
            .monotonic_now()
            .after(std::time::Duration::from_secs(1));
        Box::pin(async move { clock.sleep_until(due).await })
    }

    fn offer_notice(
        &self,
        notice: central_link_call_composition::CommittedApprovalNotice,
        attempt: ApprovalTry,
    ) -> Pin<
        Box<
            dyn Future<
                    Output = Result<
                        ApprovalMacCall<central_link_call_composition::NoticeAnswer>,
                        CallFailure,
                    >,
                > + Send,
        >,
    > {
        let (organization_id, destination, request_id) = notice.into_destination();
        let target = ApprovalNoticeTarget {
            organization_id,
            machine_id: destination.enrollment.machine_id,
            enrollment_id: destination.enrollment.enrollment_id,
            session_id: destination.session_id,
        };
        let address = MacCallAddress::ApprovalNotice(target.clone());
        let item = MacCallDeliveryKey::Notice(request_id.clone(), target.session_id.clone());
        let registry = self.registry.clone();
        let clock = self.clock.clone();
        let runtime = self.runtime.get().and_then(Weak::upgrade);
        Box::pin(async move {
            let (attachment, socket, ended) =
                registry.select_delivery_socket(&target.organization_id, &address)?;
            let starter = NativeRecoveryStarter {
                runtime: runtime.as_ref().map(Arc::downgrade),
                registry: registry.clone(),
                clock: clock.clone(),
                address: address.clone(),
                attachment,
                ended: ended.clone(),
            };
            let approval_attempt = match claim_attempt(&socket, item.clone(), attempt, starter) {
                Ok(attempt) => attempt,
                Err(skip) => return Ok(ApprovalMacCall::Skipped(skip)),
            };
            #[cfg(feature = "test-support")]
            if let Some(runtime) = &runtime {
                let paused = runtime
                    .runtime()
                    .pause_points()
                    .reached_central(fleet_runtime::PausePoint::BeforeApprovalNoticeWrite);
                let cancelled = tokio::select! {
                    biased;
                    () = ended.cancelled() => true,
                    () = paused => false,
                };
                if cancelled {
                    approval_attempt.finish(ApprovalAttemptEnd::Missed);
                    return Err(CallFailure::NeverReached);
                }
            }
            let request = ApprovalNoticeRpc::request(Envelope {
                target: target.clone(),
                body: central_link_protocol::approval_rpc::ApprovalNotice { request_id },
            });
            let pending = socket.enqueue_claimed_approval(
                FreshCorrelationId::mint_at(clock.now().unix_millis()),
                clock.monotonic_now().after(TYPED_LINK_CALL_TIMEOUT),
                request,
                address.clone(),
                item,
            );
            let result = match pending {
                Ok(pending) => match pending.wait_approval(clock.as_ref()).await {
                    Ok(PendingApprovalOutcome::Settled) => {
                        approval_attempt.finish(ApprovalAttemptEnd::Settled);
                        return Ok(ApprovalMacCall::Settled);
                    }
                    Ok(PendingApprovalOutcome::Replied(frame)) => Ok(frame),
                    Err(failure) => Err(failure),
                },
                Err(EnqueueApprovalError::CapacityFull) => {
                    approval_attempt.finish(ApprovalAttemptEnd::Deferred);
                    return Ok(ApprovalMacCall::Skipped(ApprovalMacCallSkip::LedgerFull));
                }
                Err(EnqueueApprovalError::Failed(failure)) => Err(failure),
            };
            let reply =
                result.and_then(|frame| finish_mac_call::<ApprovalNoticeRpc>(&target, frame));
            let outcome = match &reply {
                Ok(TypedCallResult::Answered {
                    reply:
                        Envelope {
                            body:
                                central_link_protocol::approval_rpc::ApprovalNoticeReply::Received {},
                            ..
                        },
                }) => ApprovalAttemptEnd::Done,
                _ => ApprovalAttemptEnd::Missed,
            };
            approval_attempt.finish(outcome);
            match reply? {
                TypedCallResult::Answered { reply } => {
                    Ok(ApprovalMacCall::Attempted(Ok(reply.body)))
                }
                TypedCallResult::Refused { reason } => Ok(ApprovalMacCall::Attempted(Err(reason))),
            }
        })
    }

    fn reclaim_mac_call(
        &self,
        address: MacCallAddress,
        item: MacCallDeliveryKey,
    ) -> LinkCallCompletion {
        let registry = self.registry.clone();
        let runtime = self.runtime.get().and_then(Weak::upgrade);
        let clock = self.clock.clone();
        Box::pin(async move {
            let Some(organization) = address.organization_id() else {
                return;
            };
            let Ok((attachment, socket, ended)) =
                registry.select_delivery_socket(organization, &address)
            else {
                return;
            };
            if socket.reclaim_settled_item(&item)
                && let Some(runtime) = runtime
            {
                schedule_socket_recovery(
                    runtime, registry, clock, socket, address, attachment, ended,
                );
            }
        })
    }

    fn observe(&self, observation: fleet_contracts::CentralObservation) {
        crate::native_logging::observe(observation);
    }

    #[cfg(feature = "test-support")]
    fn fixture_mac_delivery_event(
        &self,
        event: central_link_call_composition::FixtureMacDeliveryEvent,
    ) -> LinkCallCompletion {
        use central_link_call_composition::FixtureMacDeliveryEvent as Event;
        use fleet_runtime::PausePoint;
        let point = match event {
            Event::BeforeMacEndingOffer => PausePoint::BeforeMacEndingOffer,
            Event::AfterMacEndingOffer => PausePoint::AfterMacEndingOffer,
            Event::BeforeMacNoticeOffer => PausePoint::BeforeMacNoticeOffer,
            Event::AfterMacNoticeOffer => PausePoint::AfterMacNoticeOffer,
            Event::MacEndingRecoveryStarted => PausePoint::MacEndingRecoveryStarted,
            Event::MacEndingRecoveryFinished => PausePoint::MacEndingRecoveryFinished,
        };
        let runtime = self.runtime.get().and_then(Weak::upgrade);
        Box::pin(async move {
            if let Some(runtime) = runtime {
                runtime
                    .runtime()
                    .pause_points()
                    .reached_central(point)
                    .await;
            }
        })
    }

    #[cfg(feature = "test-support")]
    fn fixture_delivery_answer_applied(&self) -> collaboration_central_core::LinkCallCompletion {
        let runtime = self.runtime.get().and_then(Weak::upgrade);
        Box::pin(async move {
            if let Some(runtime) = runtime {
                runtime
                    .runtime()
                    .pause_points()
                    .reached_central(fleet_runtime::PausePoint::ApprovalEndingAnswerApplied)
                    .await;
            }
        })
    }

    fn select(
        &self,
        target: ApprovalHolderTarget,
        request_id: workspace_ids::ApprovalRequestId,
        attempt: ApprovalTry,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<ApprovalMacCall<SelectedApprovalSocket>, CallFailure>>
                + Send,
        >,
    > {
        let registry = self.registry.clone();
        let item = MacCallDeliveryKey::Ending(request_id, target.router_run.clone());
        let runtime = self.runtime.get().and_then(Weak::upgrade);
        let clock = self.clock.clone();
        Box::pin(async move {
            let (attachment, sender, ended) = registry.select_approval_socket(&target)?;
            let starter = NativeRecoveryStarter {
                runtime: runtime.as_ref().map(Arc::downgrade),
                registry: registry.clone(),
                clock: clock.clone(),
                address: MacCallAddress::DeliverEnding(target.clone()),
                attachment: attachment.clone(),
                ended: ended.clone(),
            };
            let approval_attempt = match claim_attempt(&sender, item.clone(), attempt, starter) {
                Ok(attempt) => attempt,
                Err(skip) => return Ok(ApprovalMacCall::Skipped(skip)),
            };
            let runtime = runtime.ok_or(CallFailure::NeverReached)?;
            let Ok(MachineLinkRequestAuthority::Admitted(machine)) =
                runtime.restore_machine_link_request(&attachment).await
            else {
                return Err(CallFailure::NeverReached);
            };
            let answer_runtime = runtime.clone();
            let answer_target = target.clone();
            let answer_sender = sender.clone();
            Ok(ApprovalMacCall::Attempted(SelectedApprovalSocket {
                machine,
                ended: Box::pin(ended.cancelled_owned()),
                apply_answer: Box::new(move |apply| {
                    Box::pin(async move {
                        let _turn = answer_runtime
                            .runtime()
                            .take_central_turn_for_admission()
                            .await;
                        let Some(attachment) =
                            registry.current_approval_attachment(&answer_target, &answer_sender)
                        else {
                            return;
                        };
                        if let Ok(Ok(current)) = answer_runtime
                            .restore_machine_in_held_turn(&attachment)
                            .await
                        {
                            apply(current).await;
                        }
                    })
                }),
                finish: Box::new(move |outcome| {
                    approval_attempt.finish(outcome);
                    Box::pin(async {})
                }),
                send: Box::new(move |request| {
                    Box::pin(async move {
                        let deadline = clock.monotonic_now().after(TYPED_LINK_CALL_TIMEOUT);
                        #[cfg(feature = "test-support")]
                        runtime
                            .runtime()
                            .pause_points()
                            .reached_central(fleet_runtime::PausePoint::BeforeApprovalEndingEnqueue)
                            .await;
                        let correlation = FreshCorrelationId::mint_at(clock.now().unix_millis());
                        let call = DeliverEndingRpc::request(Envelope {
                            target: target.clone(),
                            body: *request,
                        });
                        let address = MacCallAddress::from(&call);
                        let response = match sender.enqueue_claimed_approval(
                            correlation,
                            deadline,
                            call,
                            address,
                            item,
                        ) {
                            Ok(pending) => pending.wait_approval(clock.as_ref()).await,
                            Err(EnqueueApprovalError::CapacityFull) => {
                                return Ok(EndingSendOutcome::LedgerFull);
                            }
                            Err(EnqueueApprovalError::Failed(failure)) => Err(failure),
                        };
                        #[cfg(feature = "test-support")]
                        if matches!(response, Err(CallFailure::NeverReached)) {
                            runtime
                                .runtime()
                                .pause_points()
                                .reached_central(
                                    fleet_runtime::PausePoint::ApprovalEndingNeverReached,
                                )
                                .await;
                        }
                        match response? {
                            PendingApprovalOutcome::Settled => Ok(EndingSendOutcome::Settled),
                            PendingApprovalOutcome::Replied(frame) => {
                                Ok(EndingSendOutcome::Replied(finish_mac_call::<
                                    DeliverEndingRpc,
                                >(
                                    &target, frame
                                )?))
                            }
                        }
                    })
                }),
            }))
        })
    }
}

struct NativeRecoveryStarter {
    runtime: Option<Weak<Runtime>>,
    registry: MachinePushRegistry,
    clock: Arc<dyn RuntimeClock>,
    address: MacCallAddress,
    attachment: fleet_contracts::MachineConnectionAttachment,
    ended: tokio_util::sync::CancellationToken,
}

struct NativeApprovalAttempt {
    socket: MacCallSender,
    item: Option<MacCallDeliveryKey>,
    starter: Option<NativeRecoveryStarter>,
}

fn claim_attempt(
    socket: &MacCallSender,
    item: MacCallDeliveryKey,
    attempt: ApprovalTry,
    starter: NativeRecoveryStarter,
) -> Result<NativeApprovalAttempt, ApprovalMacCallSkip> {
    match socket.claim_approval_item(item.clone(), attempt) {
        Ok(()) => Ok(NativeApprovalAttempt {
            socket: socket.clone(),
            item: Some(item),
            starter: Some(starter),
        }),
        Err(MacCallSkip::FirstSaturation { capacity }) => {
            crate::native_logging::observe(
                fleet_contracts::CentralObservation::MacCallLedgerSaturated { capacity },
            );
            Err(ApprovalMacCallSkip::LedgerFull)
        }
        Err(MacCallSkip::Saturated) => Err(ApprovalMacCallSkip::LedgerFull),
        Err(MacCallSkip::KindNotAdvertised | MacCallSkip::AlreadyOffered) => {
            Err(ApprovalMacCallSkip::NotNeeded)
        }
    }
}

impl NativeApprovalAttempt {
    fn finish(mut self, outcome: ApprovalAttemptEnd) {
        self.finish_item(outcome);
    }

    fn finish_item(&mut self, outcome: ApprovalAttemptEnd) {
        let Some(item) = self.item.take() else {
            return;
        };
        let resume = match outcome {
            ApprovalAttemptEnd::Done => self.socket.complete_approval_item(&item),
            ApprovalAttemptEnd::Settled => self.socket.settle_approval_item(&item),
            ApprovalAttemptEnd::Missed => self.socket.finish_approval_item(&item),
            ApprovalAttemptEnd::Deferred => self.socket.defer_approval_item(&item),
        };
        if resume
            && let Some(starter) = self.starter.take()
            && let Some(runtime) = starter.runtime.and_then(|weak| weak.upgrade())
        {
            schedule_socket_recovery(
                runtime,
                starter.registry,
                starter.clock,
                self.socket.clone(),
                starter.address,
                starter.attachment,
                starter.ended,
            );
        }
    }
}

impl Drop for NativeApprovalAttempt {
    fn drop(&mut self) {
        self.finish_item(ApprovalAttemptEnd::Missed);
    }
}

fn schedule_socket_recovery(
    runtime: Arc<Runtime>,
    registry: MachinePushRegistry,
    clock: Arc<dyn RuntimeClock>,
    socket: MacCallSender,
    address: MacCallAddress,
    attachment: fleet_contracts::MachineConnectionAttachment,
    ended: tokio_util::sync::CancellationToken,
) {
    let (holder_run, notices) = socket.recovery_kinds();
    if holder_run.is_none() && !notices {
        return;
    }
    if socket
        .approval_rounds(None)
        .is_some_and(|rounds| rounds.mark_recovery_due_if_active(holder_run.clone(), notices))
    {
        return;
    }
    let spawn_registry = registry.clone();
    spawn_registry.spawn_socket_completion(ended, async move {
        let Some(organization) = address.organization_id() else {
            return;
        };
        let mut machine = None;
        for attempt in 0..2_u8 {
            if attempt > 0 {
                let due = clock
                    .monotonic_now()
                    .after(std::time::Duration::from_secs(1));
                clock.sleep_until(due).await;
            }
            let Ok((current, selected, _)) =
                registry.select_delivery_socket(organization, &address)
            else {
                return;
            };
            if !socket.same_socket(&selected) || current != attachment {
                return;
            }
            match runtime.restore_machine_link_request(&current).await {
                Ok(MachineLinkRequestAuthority::Admitted(admitted)) => {
                    machine = Some(admitted);
                    break;
                }
                Ok(MachineLinkRequestAuthority::TemporarilyUnavailable) => continue,
                Ok(MachineLinkRequestAuthority::Refused(_)) | Err(_) => return,
            }
        }
        let Some(machine) = machine else {
            return;
        };
        let (holder_run, notices) = socket.recovery_kinds();
        if (holder_run.is_some() || notices)
            && let Some(recovery) = runtime.recover_approval_round(machine, holder_run, notices)
        {
            recovery.await;
        }
    });
}
