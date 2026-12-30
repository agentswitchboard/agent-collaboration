use super::super::workspace_pending_mac_calls::{BeginMacCallError, PendingMacCalls};
use super::{
    MacCallAddress, MacLinkRpc, OrgRuntime, SocketAttachment, attachment_permits,
    is_current_socket, matching_attachment, socket_open, socket_tag,
};
use crate::worker_clock::WorkspaceClock;
use central_link_call_composition::{
    ApprovalAttemptEnd, ApprovalDeliveryTransport, ApprovalMacCall, ApprovalMacCallSkip,
    ApprovalTry, EndingSendOutcome, SelectedApprovalSocket, SocketApprovalRounds,
};
use central_link_protocol::{
    MacCall, MacCallDeliveryKey, MacCallKind, MacCallSkip, TypedCallResult,
    approval_rpc::{
        ApprovalHolderTarget, ApprovalNoticeRpc, ApprovalNoticeTarget, DeliverEndingRpc,
    },
};
use collaboration_central_core::{
    LinkCallCompletion, MachineLinkRequestAuthority, TYPED_LINK_CALL_TIMEOUT, finish_mac_call,
};
use fleet_rpc::{CallFailure, Envelope};
use fleet_runtime_ports::Clock;
use futures_util::future::{Either, FutureExt, select};
use std::{
    future::Future,
    pin::{Pin, pin},
    sync::{Arc, OnceLock, Weak},
};
use worker::{
    State, WebSocket,
    send::{SendFuture, SendWrapper},
};

pub(in super::super) struct WorkerApprovalDelivery {
    state: Arc<SendWrapper<State>>,
    clock: WorkspaceClock,
    pending: PendingMacCalls,
    runtime: OnceLock<Weak<OrgRuntime>>,
}

impl WorkerApprovalDelivery {
    pub(in super::super) fn new(
        state: Arc<SendWrapper<State>>,
        clock: WorkspaceClock,
        pending: PendingMacCalls,
    ) -> Self {
        Self {
            state,
            clock,
            pending,
            runtime: OnceLock::new(),
        }
    }

    pub(in super::super) fn install_runtime(&self, runtime: &Arc<OrgRuntime>) {
        let _ = self.runtime.set(Arc::downgrade(runtime));
    }
}

enum WorkerWriteStart<Written> {
    Written(Written),
    Settled,
    CapacityFull,
}

impl ApprovalDeliveryTransport for WorkerApprovalDelivery {
    fn lease_runs(&self) -> Vec<ApprovalHolderTarget> {
        self.state
            .get_websockets()
            .into_iter()
            .filter(socket_open)
            .filter_map(|socket| {
                let attachment = SocketAttachment::read(&socket).ok()??;
                let machine = attachment.authority.machine_id();
                if attachment.mac_vocabulary < central_link_protocol::MacVocabulary::V6
                    || !attachment
                        .mac_calls
                        .handles(MacCallKind::ActivateApprovalLease)
                    || !attachment
                        .mac_calls
                        .handles(MacCallKind::ClearApprovalLease)
                    || !attachment.mac_calls.handles(MacCallKind::DeliverEnding)
                    || !is_current_socket(&self.state, &socket, machine)
                {
                    return None;
                }
                Some(ApprovalHolderTarget {
                    organization_id: attachment.authority.organization_id().clone(),
                    machine_id: machine.clone(),
                    enrollment_id: attachment.authority.enrollment_id().clone(),
                    router_run: attachment.registered_run?,
                })
            })
            .collect()
    }

    fn schedule_lease(&self, address: &MacCallAddress, task: LinkCallCompletion) {
        if let Some(socket) = self
            .state
            .get_websockets_with_tag(address.machine_id().as_str())
            .into_iter()
            .find(socket_open)
        {
            self.pending
                .run_socket_completion(&self.state, &socket, task);
        } else {
            worker::console_warn!("lease socket unavailable during scheduling");
        }
    }

    fn wait_for_activation_retry(&self, delay: std::time::Duration) -> LinkCallCompletion {
        let clock = self.clock.clone();
        let due = clock.now().after(delay);
        Box::pin(SendFuture::new(async move { clock.wait_until(due).await }))
    }

    fn send_lease(&self, call: MacCall) -> LinkCallCompletion {
        let state = self.state.clone();
        let runtime = self.runtime.get().and_then(Weak::upgrade);
        let pending = self.pending.clone();
        let clock = self.clock.clone();
        Box::pin(SendFuture::new(async move {
            let Some(runtime) = runtime else {
                worker::console_warn!("lease runtime unavailable");
                return;
            };
            let address = MacCallAddress::from(&call);
            let Some(org) = address.organization_id().cloned() else {
                worker::console_warn!("approval lease socket or authority unavailable");
                return;
            };
            let Some(socket) = state
                .get_websockets_with_tag(address.machine_id().as_str())
                .into_iter()
                .find(socket_open)
            else {
                worker::console_warn!("approval lease socket or authority unavailable");
                return;
            };
            let deadline = clock.now().after(TYPED_LINK_CALL_TIMEOUT);
            let written = {
                let _turn = runtime.runtime().take_central_turn_for_admission().await;
                if !is_current_socket(&state, &socket, address.machine_id()) {
                    worker::console_warn!("approval lease socket or authority unavailable");
                    return;
                }
                let Ok(attachment) = matching_attachment(&socket, &address, &org) else {
                    worker::console_warn!("approval lease socket or authority unavailable");
                    return;
                };
                if attachment.mac_vocabulary < central_link_protocol::MacVocabulary::V6
                    || attachment.mac_calls.check_request(&call).is_err()
                    || restore_before_write(&runtime, &pending, &state, &socket, &attachment)
                        .await
                        .is_err()
                {
                    worker::console_warn!("approval lease socket or authority unavailable");
                    return;
                }
                let Some(tag) = socket_tag(&state, &socket) else {
                    worker::console_warn!("approval lease socket or authority unavailable");
                    return;
                };
                pending.begin_mac_call(&clock, &socket, tag, Box::new(call), address, deadline)
            };
            let answer = match written {
                Ok(attempt) => attempt.wait_for_authorized_reply(&clock).await,
                Err(_) => {
                    worker::console_warn!("could not enqueue approval lease call");
                    return;
                }
            };
            let accepted = matches!(&answer, Ok(TypedCallResult::Answered {reply:central_link_protocol::MacCallReply::ActivateApprovalLease(envelope)}) if envelope.body == central_link_protocol::approval_rpc::ActivateApprovalLeaseReply::Accepted {})
                || matches!(&answer, Ok(TypedCallResult::Answered {reply:central_link_protocol::MacCallReply::ClearApprovalLease(envelope)}) if envelope.body == central_link_protocol::approval_rpc::ClearApprovalLeaseReply::Cleared {});
            if !accepted {
                worker::console_warn!("approval lease call was lost, refused or holder not ready");
            }
        }))
    }

    fn rounds_for(
        &self,
        address: &MacCallAddress,
        first_key: Option<&MacCallDeliveryKey>,
    ) -> Option<Arc<SocketApprovalRounds>> {
        let organization = address.organization_id()?;
        let socket = self
            .state
            .get_websockets_with_tag(address.machine_id().as_str())
            .into_iter()
            .find(socket_open)?;
        if let Ok(Some(attachment)) = SocketAttachment::read(&socket)
            && (!attachment_permits(&attachment, address, organization)
                || first_key.is_some_and(|key| attachment.mac_calls.remembers(key)))
        {
            return None;
        }
        let tag = socket_tag(&self.state, &socket)?;
        Some(self.pending.rounds_for(tag))
    }

    fn rounds_for_machine(
        &self,
        machine: &collaboration_central_core::ValidatedMachineConnection,
    ) -> Option<Arc<SocketApprovalRounds>> {
        let socket = self
            .state
            .get_websockets_with_tag(machine.machine_id().as_str())
            .into_iter()
            .find(socket_open)?;
        let attachment = SocketAttachment::read(&socket).ok()??;
        if attachment.authority.organization_id() != machine.organization_id()
            || attachment.authority.machine_id() != machine.machine_id()
            || attachment.authority.enrollment_id() != machine.enrollment_id()
        {
            return None;
        }
        let tag = socket_tag(&self.state, &socket)?;
        Some(self.pending.rounds_for(tag))
    }

    fn excluded_from_recovery_pass(
        &self,
        machine: &collaboration_central_core::ValidatedMachineConnection,
    ) -> Vec<MacCallDeliveryKey> {
        let Some(socket) = self
            .state
            .get_websockets_with_tag(machine.machine_id().as_str())
            .into_iter()
            .find(socket_open)
        else {
            return Vec::new();
        };
        let Ok(Some(attachment)) = SocketAttachment::read(&socket) else {
            return Vec::new();
        };
        if attachment.authority.organization_id() != machine.organization_id()
            || attachment.authority.machine_id() != machine.machine_id()
            || attachment.authority.enrollment_id() != machine.enrollment_id()
        {
            return Vec::new();
        }
        attachment
            .mac_calls
            .excluded_from_renewal()
            .cloned()
            .collect()
    }

    fn wait_for_retry(&self) -> LinkCallCompletion {
        let clock = self.clock.clone();
        let due = clock.now().after(std::time::Duration::from_secs(1));
        Box::pin(SendFuture::new(async move { clock.wait_until(due).await }))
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
        let runtime = self.runtime.get().and_then(Weak::upgrade);
        let state = self.state.clone();
        let clock = self.clock.clone();
        let pending_calls = self.pending.clone();
        Box::pin(SendFuture::new(async move {
            let runtime = runtime.ok_or(CallFailure::NeverReached)?;
            let (organization_id, destination, request_id) = notice.into_destination();
            let target = ApprovalNoticeTarget {
                organization_id,
                machine_id: destination.enrollment.machine_id,
                enrollment_id: destination.enrollment.enrollment_id,
                session_id: destination.session_id,
            };
            let item = MacCallDeliveryKey::Notice(request_id.clone(), target.session_id.clone());
            let socket = state
                .get_websockets_with_tag(target.machine_id.as_str())
                .into_iter()
                .find(socket_open)
                .ok_or(CallFailure::NeverReached)?;
            let starter = WorkerRecoveryStarter {
                runtime: Arc::downgrade(&runtime),
                state: state.clone(),
                clock: clock.clone(),
                pending: pending_calls.clone(),
            };
            let approval_attempt = match claim_worker_attempt(&socket, item, attempt, starter)? {
                Ok(attempt) => attempt,
                Err(skip) => return Ok(ApprovalMacCall::Skipped(skip)),
            };
            let tag = socket_tag(&state, &socket).ok_or(CallFailure::NeverReached)?;
            let stopped = pending_calls.socket_ended(tag.clone());
            let write = async {
                #[cfg(feature = "test-support")]
                runtime
                    .runtime()
                    .pause_points()
                    .reached_central(fleet_runtime::PausePoint::BeforeApprovalNoticeWrite)
                    .await;
                let _turn = runtime.runtime().take_central_turn_for_admission().await;
                let request = ApprovalNoticeRpc::request(Envelope {
                    target: target.clone(),
                    body: central_link_protocol::approval_rpc::ApprovalNotice { request_id },
                });
                let address = MacCallAddress::from(&request);
                let MacCall::ApprovalNotice(notice) = &request else {
                    return Err(CallFailure::NeverReached);
                };
                match runtime.approval_notice_deadline_in_held_turn(notice).await {
                    Ok(Some(approval_deadline))
                        if clock.now().unix_millis() < approval_deadline.timestamp_millis() => {}
                    Ok(_) => return Ok(WorkerWriteStart::Settled),
                    Err(failure) => {
                        worker::console_warn!(
                            "could not validate queued approval notice: {failure:?}"
                        );
                        return Err(CallFailure::NeverReached);
                    }
                }
                if !is_current_socket(&state, &socket, &target.machine_id) {
                    return Err(CallFailure::NeverReached);
                }
                let attachment = matching_attachment(&socket, &address, &target.organization_id)?;
                restore_before_write(&runtime, &pending_calls, &state, &socket, &attachment)
                    .await?;
                match pending_calls.begin_approval_mac_call(
                    &clock,
                    &socket,
                    tag,
                    Box::new(request),
                    address,
                    clock.now().after(TYPED_LINK_CALL_TIMEOUT),
                ) {
                    Ok(written) => Ok(WorkerWriteStart::Written(written)),
                    Err(BeginMacCallError::CapacityFull) => Ok(WorkerWriteStart::CapacityFull),
                    Err(BeginMacCallError::Failed(failure)) => Err(failure),
                }
            };
            let attempt = match select(stopped, pin!(write)).await {
                Either::Left(_) => Err(CallFailure::NeverReached),
                Either::Right((attempt, _)) => attempt,
            };
            #[cfg(feature = "test-support")]
            runtime
                .runtime()
                .pause_points()
                .reached_central(fleet_runtime::PausePoint::AfterApprovalNoticeAttempt)
                .await;
            let written = match attempt {
                Ok(WorkerWriteStart::Settled) => {
                    approval_attempt.finish(ApprovalAttemptEnd::Settled);
                    return Ok(ApprovalMacCall::Settled);
                }
                Ok(WorkerWriteStart::CapacityFull) => {
                    approval_attempt.finish(ApprovalAttemptEnd::Deferred);
                    return Ok(ApprovalMacCall::Skipped(ApprovalMacCallSkip::LedgerFull));
                }
                Ok(WorkerWriteStart::Written(written)) => Ok(written),
                Err(failure) => Err(failure),
            };
            let answer = match written {
                Ok(written) => written.wait_for_authorized_reply(&clock).await,
                Err(failure) => Err(failure),
            };
            let reply =
                answer.and_then(|frame| finish_mac_call::<ApprovalNoticeRpc>(&target, frame));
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
        }))
    }

    fn reclaim_mac_call(
        &self,
        address: MacCallAddress,
        item: MacCallDeliveryKey,
    ) -> LinkCallCompletion {
        let runtime = self.runtime.get().and_then(Weak::upgrade);
        let state = self.state.clone();
        let clock = self.clock.clone();
        let pending_calls = self.pending.clone();
        Box::pin(SendFuture::new(async move {
            let Some(organization) = address.organization_id() else {
                return;
            };
            let Some(socket) = state
                .get_websockets_with_tag(address.machine_id().as_str())
                .into_iter()
                .find(socket_open)
            else {
                return;
            };
            let Ok(mut attachment) = matching_attachment(&socket, &address, organization) else {
                return;
            };
            let resume = attachment.mac_calls.reclaim_settled(&item);
            if attachment.save(&socket).is_ok()
                && resume
                && let Some(runtime) = runtime
            {
                schedule_worker_recovery(&runtime, &state, &clock, &socket, &pending_calls);
            }
        }))
    }

    fn observe(&self, observation: fleet_contracts::CentralObservation) {
        crate::signin_observation::observe_signin(observation);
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
        Box::pin(SendFuture::new(async move {
            if let Some(runtime) = runtime {
                runtime
                    .runtime()
                    .pause_points()
                    .reached_central(point)
                    .await;
            }
        }))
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
        let runtime = self.runtime.get().and_then(Weak::upgrade);
        let state = self.state.clone();
        let clock = self.clock.clone();
        let pending_calls = self.pending.clone();
        Box::pin(SendFuture::new(async move {
            let runtime = runtime.ok_or(CallFailure::NeverReached)?;
            let address = MacCallAddress::DeliverEnding(target.clone());
            let socket = state
                .get_websockets_with_tag(target.machine_id.as_str())
                .into_iter()
                .find(socket_open)
                .ok_or(CallFailure::NeverReached)?;
            // Selection only reads the authority; the answer applies in its own turn.
            let authority = SocketAttachment::read(&socket)
                .map_err(|_| CallFailure::NeverReached)?
                .ok_or(CallFailure::NeverReached)?;
            if !attachment_permits(&authority, &address, &target.organization_id) {
                return Ok(ApprovalMacCall::Skipped(ApprovalMacCallSkip::NotNeeded));
            }
            let machine =
                restore_before_write(&runtime, &pending_calls, &state, &socket, &authority).await?;
            let item = MacCallDeliveryKey::Ending(request_id, target.router_run.clone());
            let starter = WorkerRecoveryStarter {
                runtime: Arc::downgrade(&runtime),
                state: state.clone(),
                clock: clock.clone(),
                pending: pending_calls.clone(),
            };
            let approval_attempt = match claim_worker_attempt(&socket, item, attempt, starter)? {
                Ok(attempt) => attempt,
                Err(skip) => return Ok(ApprovalMacCall::Skipped(skip)),
            };
            let tag = socket_tag(&state, &socket).ok_or(CallFailure::NeverReached)?;
            let stopped = pending_calls.socket_ended(tag.clone()).map(|_| ()).shared();
            let stopped_before_write = stopped.clone();
            let socket = Arc::new(SendWrapper::new(socket));
            let answer_socket = socket.clone();
            let answer_state = state.clone();
            let answer_runtime = runtime.clone();
            let answer_target = target.clone();
            let answer_address = address.clone();
            Ok(ApprovalMacCall::Attempted(SelectedApprovalSocket {
                machine,
                ended: Box::pin(stopped),
                apply_answer: Box::new(move |apply| {
                    Box::pin(SendFuture::new(async move {
                        let _turn = answer_runtime
                            .runtime()
                            .take_central_turn_for_admission()
                            .await;
                        if !is_current_socket(
                            &answer_state,
                            &answer_socket,
                            &answer_target.machine_id,
                        ) {
                            return;
                        }
                        let Ok(attachment) = matching_attachment(
                            &answer_socket,
                            &answer_address,
                            &answer_target.organization_id,
                        ) else {
                            return;
                        };
                        if let Ok(Ok(current)) = answer_runtime
                            .restore_machine_in_held_turn(&attachment.authority)
                            .await
                        {
                            apply(current).await;
                        }
                    }))
                }),
                finish: Box::new(move |outcome| {
                    approval_attempt.finish(outcome);
                    Box::pin(async {})
                }),
                send: Box::new(move |request| {
                    Box::pin(SendFuture::new(async move {
                        let call = DeliverEndingRpc::request(Envelope {
                            target: target.clone(),
                            body: *request,
                        });
                        let write = async {
                            #[cfg(feature = "test-support")]
                            if let Some(canceled) = pending_calls.approval_before_write() {
                                let held = runtime.runtime().pause_points().reached_central(
                                    fleet_runtime::PausePoint::BeforeApprovalEndingWrite,
                                );
                                if matches!(select(canceled, pin!(held)).await, Either::Left(_)) {
                                    return Err(CallFailure::NeverReached);
                                }
                            }
                            let _turn = runtime.runtime().take_central_turn_for_admission().await;
                            if !is_current_socket(&state, &socket, &target.machine_id) {
                                return Err(CallFailure::NeverReached);
                            }
                            let MacCall::DeliverEnding(ending) = &call else {
                                return Err(CallFailure::NeverReached);
                            };
                            if !runtime
                                .approval_ending_is_owed_in_held_turn(
                                    &ending.target,
                                    ending.body.request_id(),
                                )
                                .await
                                .map_err(|_| CallFailure::NeverReached)?
                            {
                                return Ok(WorkerWriteStart::Settled);
                            }
                            if !is_current_socket(&state, &socket, &target.machine_id) {
                                return Err(CallFailure::NeverReached);
                            }
                            let current =
                                matching_attachment(&socket, &address, &target.organization_id)?;
                            restore_before_write(
                                &runtime,
                                &pending_calls,
                                &state,
                                &socket,
                                &current,
                            )
                            .await?;
                            match pending_calls.begin_approval_mac_call(
                                &clock,
                                &socket,
                                tag,
                                Box::new(call),
                                address,
                                clock.now().after(TYPED_LINK_CALL_TIMEOUT),
                            ) {
                                Ok(written) => Ok(WorkerWriteStart::Written(written)),
                                Err(BeginMacCallError::CapacityFull) => {
                                    Ok(WorkerWriteStart::CapacityFull)
                                }
                                Err(BeginMacCallError::Failed(failure)) => Err(failure),
                            }
                        };
                        let stop = stopped_before_write;
                        let write = match select(pin!(stop), pin!(write)).await {
                            Either::Left(_) => Err(CallFailure::NeverReached),
                            Either::Right((write, _)) => write,
                        };
                        #[cfg(feature = "test-support")]
                        if matches!(write, Err(CallFailure::NeverReached)) {
                            runtime
                                .runtime()
                                .pause_points()
                                .reached_central(
                                    fleet_runtime::PausePoint::ApprovalEndingNeverReached,
                                )
                                .await;
                        }
                        match write? {
                            WorkerWriteStart::Settled => Ok(EndingSendOutcome::Settled),
                            WorkerWriteStart::CapacityFull => Ok(EndingSendOutcome::LedgerFull),
                            WorkerWriteStart::Written(written) => {
                                let answer = written.wait_for_authorized_reply(&clock).await?;
                                Ok(EndingSendOutcome::Replied(finish_mac_call::<
                                    DeliverEndingRpc,
                                >(
                                    &target, answer
                                )?))
                            }
                        }
                    }))
                }),
            }))
        }))
    }
}

struct WorkerRecoveryStarter {
    runtime: Weak<OrgRuntime>,
    state: Arc<SendWrapper<State>>,
    clock: WorkspaceClock,
    pending: PendingMacCalls,
}

struct WorkerApprovalAttempt {
    socket: SendWrapper<WebSocket>,
    item: Option<MacCallDeliveryKey>,
    starter: Option<WorkerRecoveryStarter>,
}

fn claim_worker_attempt(
    socket: &WebSocket,
    item: MacCallDeliveryKey,
    attempt: ApprovalTry,
    starter: WorkerRecoveryStarter,
) -> Result<Result<WorkerApprovalAttempt, ApprovalMacCallSkip>, CallFailure> {
    let mut attachment = SocketAttachment::read(socket)
        .map_err(|_| CallFailure::NeverReached)?
        .ok_or(CallFailure::NeverReached)?;
    let admission = attempt.claim(&mut attachment.mac_calls, item.clone());
    match admission {
        Ok(()) => {
            attachment
                .save(socket)
                .map_err(|_| CallFailure::NeverReached)?;
            Ok(Ok(WorkerApprovalAttempt {
                socket: SendWrapper::new(socket.clone()),
                item: Some(item),
                starter: Some(starter),
            }))
        }
        Err(MacCallSkip::FirstSaturation { .. } | MacCallSkip::Saturated) => {
            attachment
                .save(socket)
                .map_err(|_| CallFailure::NeverReached)?;
            if let Err(MacCallSkip::FirstSaturation { capacity }) = admission {
                crate::signin_observation::observe_signin(
                    fleet_contracts::CentralObservation::MacCallLedgerSaturated { capacity },
                );
            }
            Ok(Err(ApprovalMacCallSkip::LedgerFull))
        }
        Err(MacCallSkip::KindNotAdvertised | MacCallSkip::AlreadyOffered) => {
            Ok(Err(ApprovalMacCallSkip::NotNeeded))
        }
    }
}

impl WorkerApprovalAttempt {
    fn finish(mut self, outcome: ApprovalAttemptEnd) {
        self.finish_item(outcome);
    }

    fn finish_item(&mut self, outcome: ApprovalAttemptEnd) {
        let Some(item) = self.item.take() else {
            return;
        };
        let Ok(Some(mut current)) = SocketAttachment::read(&self.socket) else {
            return;
        };
        let resume = match outcome {
            ApprovalAttemptEnd::Done => current.mac_calls.finish_done(&item),
            ApprovalAttemptEnd::Settled => current.mac_calls.finish_settled(&item),
            ApprovalAttemptEnd::Missed => current.mac_calls.finish(&item),
            ApprovalAttemptEnd::Deferred => {
                let have_typed_call_room = self.starter.as_ref().is_some_and(|starter| {
                    socket_tag(&starter.state, &self.socket)
                        .is_some_and(|tag| !starter.pending.is_at_capacity(&tag))
                });
                current
                    .mac_calls
                    .defer_for_capacity(&item, have_typed_call_room)
            }
        };
        if current.save(&self.socket).is_ok()
            && resume
            && let Some(starter) = self.starter.take()
            && let Some(runtime) = starter.runtime.upgrade()
        {
            schedule_worker_recovery(
                &runtime,
                &starter.state,
                &starter.clock,
                &self.socket,
                &starter.pending,
            );
        }
    }
}

impl Drop for WorkerApprovalAttempt {
    fn drop(&mut self) {
        self.finish_item(ApprovalAttemptEnd::Missed);
    }
}

fn schedule_worker_recovery(
    runtime: &Arc<OrgRuntime>,
    state: &Arc<SendWrapper<State>>,
    clock: &WorkspaceClock,
    socket: &WebSocket,
    pending_calls: &PendingMacCalls,
) {
    let Ok(Some(current)) = SocketAttachment::read(socket) else {
        return;
    };
    if !is_current_socket(state, socket, current.authority.machine_id()) {
        return;
    }
    let Some(tag) = socket_tag(state, socket) else {
        return;
    };
    let run = current
        .mac_calls
        .handles(MacCallKind::DeliverEnding)
        .then_some(current.registered_run)
        .flatten();
    let notices = current.mac_calls.handles(MacCallKind::ApprovalNotice);
    if run.is_none() && !notices {
        return;
    }
    if pending_calls
        .rounds_for(tag)
        .mark_recovery_due_if_active(run.clone(), notices)
    {
        return;
    }
    let runtime = runtime.clone();
    let state_for_task = Arc::clone(state);
    let clock_for_task = clock.clone();
    let socket_for_task = SendWrapper::new(socket.clone());
    let authority = current.authority;
    pending_calls.run_socket_completion(
        state,
        socket,
        Box::pin(SendFuture::new(async move {
            let mut machine = None;
            for attempt in 0..2_u8 {
                if attempt > 0 {
                    let due = clock_for_task
                        .now()
                        .after(std::time::Duration::from_secs(1));
                    clock_for_task.wait_until(due).await;
                }
                if !is_current_socket(&state_for_task, &socket_for_task, authority.machine_id()) {
                    return;
                }
                match runtime.restore_machine_link_request(&authority).await {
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
            if !is_current_socket(&state_for_task, &socket_for_task, machine.machine_id()) {
                return;
            }
            if let Some(recovery) = runtime.recover_approval_round(machine, run, notices) {
                recovery.await;
            }
        })),
    );
}

async fn restore_before_write(
    runtime: &OrgRuntime,
    pending: &PendingMacCalls,
    state: &worker::State,
    socket: &worker::WebSocket,
    attachment: &SocketAttachment,
) -> Result<collaboration_central_core::ValidatedMachineConnection, CallFailure> {
    match runtime
        .restore_machine_in_held_turn(&attachment.authority)
        .await
    {
        Ok(Ok(machine)) => Ok(machine),
        Ok(Err(cause)) => {
            let _ = pending.close(state, socket, cause.code(), None);
            Err(CallFailure::NeverReached)
        }
        Err(_) => Err(CallFailure::NeverReached),
    }
}
