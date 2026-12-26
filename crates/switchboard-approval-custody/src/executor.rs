//! Single-authority wait admission, ending claims, attempt settlement, and inline reply hand-over.

use approval_request_protocol::{DeliverEndingReply, DeliverEndingRequest};
use state_machine_core::{StateMachine as _, StateTag as _};
use switchboard_approval_holder::waiting_request::{
    LinkAttemptDisposition, WaitEffect, WaitEvent, WaitState, WaitingRequest,
    gate_access::{GateWaitEvent, may_enqueue, step_under_gate},
};
use switchboard_approval_ports::{
    ApprovalAsk, ApprovalHarnessPort, LocalApprovalRefusal, MacWaitCause, MacWaitEnded,
    ReplyHandleUnavailable, ReplyableStopCause, WaitingRequestId,
};
use switchboard_run_gate::{CallKey, LinkAdmission, LinkAttempt, RunAuthority};

use crate::{
    executor_gate::{
        StepContext, apply_single_wait_effect_locked, apply_wait_event_locked,
        publish_single_due_locked,
    },
    ports::{ApprovalIdMint, ApprovalSessionRecordPort},
    state::{
        AwaitingRunAsk, CustodyState, DueWaitForce, MAX_OUTSTANDING_WAITS, PendingWireCommand,
        WaitDurability, WaitEntry, build_raise, reply_kind_from_provider_reply,
        submission_to_writer_outcome,
    },
    wait_log::{WaitForceOutcome, WaitLogLink},
};

pub(crate) fn admit_ask_locked<Enrollment, Connection, Association, H, S, M>(
    state: &mut CustodyState<Enrollment, Connection, Association>,
    ask: ApprovalAsk,
    ctx: &StepContext<'_, H>,
    session_record: &S,
    id_mint: &M,
) -> Vec<PendingWireCommand<Enrollment, Connection>>
where
    Enrollment: Clone + Eq,
    Connection: Clone + Eq,
    Association: Clone,
    H: ApprovalHarnessPort,
    S: ApprovalSessionRecordPort<ManagedAssociation = Association>,
    M: ApprovalIdMint,
{
    let item_id = ask
        .tool_call()
        .map(|tool_call| tool_call.as_str().to_owned());
    let (scope, waiting_request, offer) = ask.into_parts();
    if state
        .run
        .as_ref()
        .is_some_and(|active| active.gate.is_terminal())
    {
        let entry = WaitEntry::new(WaitState::unbound(waiting_request.clone()), None, None);
        state.insert_wait(waiting_request.clone(), entry);
        let mut commands = Vec::new();
        apply_wait_event_locked(
            state,
            &waiting_request,
            WaitEvent::AuthorityEnded,
            ctx,
            &mut commands,
        );
        state.prune_if_forgettable(&waiting_request);
        return commands;
    }

    let Some(association) = state.bindings.get(scope.session_binding()).cloned() else {
        let entry = WaitEntry::new(
            WaitState::unbound(waiting_request.clone()),
            None,
            Some(LocalApprovalRefusal::UnregisteredSessionBinding),
        );
        state.insert_wait(waiting_request.clone(), entry);
        submit_claimed_locked(state, &waiting_request, ctx);
        state.prune_if_forgettable(&waiting_request);
        return Vec::new();
    };

    let Some(central_session_id) = session_record.central_session_id(&association) else {
        let entry = WaitEntry::new(WaitState::unbound(waiting_request.clone()), None, None);
        state.insert_wait(waiting_request.clone(), entry);
        submit_claimed_locked(state, &waiting_request, ctx);
        state.prune_if_forgettable(&waiting_request);
        return Vec::new();
    };

    if state.outstanding_count() >= MAX_OUTSTANDING_WAITS {
        let entry = WaitEntry::new(WaitState::at_capacity(waiting_request.clone()), None, None);
        state.insert_wait(waiting_request.clone(), entry);
        submit_claimed_locked(state, &waiting_request, ctx);
        state.prune_if_forgettable(&waiting_request);
        return Vec::new();
    }

    let request_id = id_mint.mint_request_id();
    let link = WaitLogLink {
        turn_id: scope.turn_id().as_str().to_owned(),
        item_id,
    };
    let Some(router_run) = state
        .run
        .as_ref()
        .map(|active| active.authority.router_run.clone())
    else {
        state.awaiting_run.push(AwaitingRunAsk {
            waiting_request,
            request_id,
            central_session_id,
            offer,
            session: association,
            link,
        });
        return Vec::new();
    };
    let raise = build_raise(
        request_id.clone(),
        central_session_id,
        router_run.clone(),
        offer,
    );
    let Ok(wait) = WaitState::bound(raise, waiting_request.clone()) else {
        tracing::error!("failed to compute canonical digest for admitted approval ask");
        ctx.harness
            .revoke_wait_binding(ctx.values.revoke_wait_binding(waiting_request.clone()));
        let release = ctx
            .harness
            .release_unstarted_wait(ctx.values.release_unstarted_wait(waiting_request.clone()));
        ctx.observer
            .on_unstarted_release(&waiting_request, release.kind());
        return Vec::new();
    };

    state.insert_wait(
        waiting_request.clone(),
        WaitEntry::new(wait, Some(request_id.clone()), None).awaiting_force(link.clone()),
    );
    // Published only once the log's record of this exact wait is forced (R49).
    state.forces_due.push(DueWaitForce {
        waiting_request,
        private_ref: request_id,
        session: association,
        link,
        router_run,
    });
    Vec::new()
}

/// The log's answer to a wait's open-force. A forced wait becomes publishable; a wait whose
/// record could not be saved is never forwarded and is refused locally as the holder having
/// no room.
pub(crate) fn wait_forced_locked<Enrollment, Connection, Association, H>(
    state: &mut CustodyState<Enrollment, Connection, Association>,
    waiting_request: &WaitingRequestId,
    outcome: WaitForceOutcome,
    ctx: &StepContext<'_, H>,
) -> Vec<PendingWireCommand<Enrollment, Connection>>
where
    Enrollment: Clone + Eq,
    Connection: Clone + Eq,
    H: ApprovalHarnessPort,
{
    // A wait that ended while its open was being forced: a landed open is closed at once with
    // the same link, and nothing about it reaches the link (R49).
    if let Some(close) = state.ended_before_forced.remove(waiting_request) {
        match outcome {
            WaitForceOutcome::Forced { .. } => state.closes_due.push(close),
            WaitForceOutcome::NotSaved => {}
        }
        return Vec::new();
    }
    let pending = state
        .waits
        .get(waiting_request)
        .is_some_and(|entry| entry.durability == WaitDurability::PendingForce);
    if !pending {
        return Vec::new();
    }
    let mut commands = Vec::new();
    match outcome {
        WaitForceOutcome::Forced { durable_ref } => {
            if let Some(entry) = state.waits.get_mut(waiting_request) {
                entry.durability = WaitDurability::Forced { durable_ref };
            }
            publish_single_due_locked(state, waiting_request, &mut commands);
        }
        WaitForceOutcome::NotSaved => {
            if let Some(removed) = state.waits.remove(waiting_request)
                && let Some(request_id) = removed.request_id
            {
                state.by_request_id.remove(&request_id);
            }
            state.wait_order.retain(|id| id != waiting_request);
            let entry = WaitEntry::new(WaitState::at_capacity(waiting_request.clone()), None, None);
            state.insert_wait(waiting_request.clone(), entry);
            submit_claimed_locked(state, waiting_request, ctx);
            state.prune_if_forgettable(waiting_request);
        }
    }
    commands
}

pub(crate) fn wait_ended_locked<Enrollment, Connection, Association, H>(
    state: &mut CustodyState<Enrollment, Connection, Association>,
    event: MacWaitEnded,
    ctx: &StepContext<'_, H>,
) -> Vec<PendingWireCommand<Enrollment, Connection>>
where
    Enrollment: Clone + Eq,
    Connection: Clone + Eq,
    H: ApprovalHarnessPort,
{
    let (waiting_request, cause) = event.into_parts();
    if let Some(pos) = state
        .awaiting_run
        .iter()
        .position(|ask| ask.waiting_request == waiting_request)
    {
        state.awaiting_run.remove(pos);
        match cause {
            MacWaitCause::TurnStopRequested => {
                let entry = WaitEntry::new(
                    WaitState::unbound(waiting_request.clone()),
                    None,
                    Some(LocalApprovalRefusal::WaitStopped(
                        ReplyableStopCause::TurnStopped,
                    )),
                );
                state.insert_wait(waiting_request.clone(), entry);
                submit_claimed_locked(state, &waiting_request, ctx);
                state.prune_if_forgettable(&waiting_request);
                return Vec::new();
            }
            MacWaitCause::SessionClosed => {
                let entry = WaitEntry::new(
                    WaitState::unbound(waiting_request.clone()),
                    None,
                    Some(LocalApprovalRefusal::WaitStopped(
                        ReplyableStopCause::SessionClosed,
                    )),
                );
                state.insert_wait(waiting_request.clone(), entry);
                submit_claimed_locked(state, &waiting_request, ctx);
                state.prune_if_forgettable(&waiting_request);
                return Vec::new();
            }
            MacWaitCause::AgentAskWithdrawn | MacWaitCause::AgentConnectionLost => {
                ctx.harness
                    .revoke_wait_binding(ctx.values.revoke_wait_binding(waiting_request.clone()));
                let release = ctx.harness.release_unstarted_wait(
                    ctx.values.release_unstarted_wait(waiting_request.clone()),
                );
                ctx.observer
                    .on_unstarted_release(&waiting_request, release.kind());
                return Vec::new();
            }
        }
    }
    if let Some(entry) = state.waits.get_mut(&waiting_request) {
        // A locally ended wait may now owe a Stop on the current connection even if an earlier
        // unanswered Raise was waiting for reconnect.
        entry.raise_retry = crate::approval_retry::CallRetry::Ready;
    }
    let wait_event = match cause {
        MacWaitCause::AgentAskWithdrawn => WaitEvent::ProviderWithdrew {
            responder: waiting_request.clone(),
        },
        MacWaitCause::TurnStopRequested
        | MacWaitCause::SessionClosed
        | MacWaitCause::AgentConnectionLost => WaitEvent::LocalStop {
            cause: cause.provider_stop_cause().holder_cause(),
        },
    };
    let mut commands = Vec::new();
    apply_wait_event_locked(state, &waiting_request, wait_event, ctx, &mut commands);
    submit_claimed_locked(state, &waiting_request, ctx);
    publish_single_due_locked(state, &waiting_request, &mut commands);
    state.prune_if_forgettable(&waiting_request);
    commands
}

pub(crate) fn reply_handle_unavailable_locked<Enrollment, Connection, Association, H>(
    state: &mut CustodyState<Enrollment, Connection, Association>,
    observation: ReplyHandleUnavailable,
    ctx: &StepContext<'_, H>,
) -> Vec<PendingWireCommand<Enrollment, Connection>>
where
    Enrollment: Clone + Eq,
    Connection: Clone + Eq,
    H: ApprovalHarnessPort,
{
    let waiting_request = observation.into_waiting_request();
    if let Some(pos) = state
        .awaiting_run
        .iter()
        .position(|ask| ask.waiting_request == waiting_request)
    {
        state.awaiting_run.remove(pos);
        ctx.harness
            .revoke_wait_binding(ctx.values.revoke_wait_binding(waiting_request.clone()));
        let release = ctx
            .harness
            .release_unstarted_wait(ctx.values.release_unstarted_wait(waiting_request.clone()));
        ctx.observer
            .on_unstarted_release(&waiting_request, release.kind());
        return Vec::new();
    }
    let mut commands = Vec::new();
    apply_wait_event_locked(
        state,
        &waiting_request,
        WaitEvent::CapabilityWithdrawn {
            responder: waiting_request.clone(),
        },
        ctx,
        &mut commands,
    );
    state.prune_if_forgettable(&waiting_request);
    commands
}

pub(crate) struct ClaimEndingResult<Enrollment, Connection> {
    pub(crate) reply: Option<DeliverEndingReply>,
    pub(crate) claimed_wait: Option<WaitingRequestId>,
    pub(crate) commands: Vec<PendingWireCommand<Enrollment, Connection>>,
}

pub(crate) fn claim_deliver_ending_locked<Enrollment, Connection, Association, H>(
    state: &mut CustodyState<Enrollment, Connection, Association>,
    authority: RunAuthority<Enrollment>,
    link: LinkAttempt<Connection>,
    request: DeliverEndingRequest,
    ctx: &StepContext<'_, H>,
) -> ClaimEndingResult<Enrollment, Connection>
where
    Enrollment: Clone + Eq,
    Connection: Clone + Eq,
    H: ApprovalHarnessPort,
{
    let Some(gate) = state.run.as_ref().map(|active| &active.gate) else {
        return ClaimEndingResult {
            reply: Some(DeliverEndingReply::HolderNotReady {}),
            claimed_wait: None,
            commands: Vec::new(),
        };
    };
    match gate.admit_link(&authority, &link) {
        LinkAdmission::Discard => {
            return ClaimEndingResult {
                reply: None,
                claimed_wait: None,
                commands: Vec::new(),
            };
        }
        LinkAdmission::NotReady => {
            return ClaimEndingResult {
                reply: Some(DeliverEndingReply::HolderNotReady {}),
                claimed_wait: None,
                commands: Vec::new(),
            };
        }
        LinkAdmission::Ready => {}
    }

    let Some(waiting_request) = state.by_request_id.get(request.request_id()).cloned() else {
        return ClaimEndingResult {
            reply: Some(DeliverEndingReply::NotHeld {}),
            claimed_wait: None,
            commands: Vec::new(),
        };
    };

    let Some(current_wait) = state
        .waits
        .get(&waiting_request)
        .map(|entry| entry.wait.clone())
    else {
        return ClaimEndingResult {
            reply: Some(DeliverEndingReply::NotHeld {}),
            claimed_wait: None,
            commands: Vec::new(),
        };
    };

    let Some(gate) = state.run.as_ref().map(|active| &active.gate) else {
        return ClaimEndingResult {
            reply: Some(DeliverEndingReply::HolderNotReady {}),
            claimed_wait: None,
            commands: Vec::new(),
        };
    };
    let was_claimed = current_wait.claimed_reply().is_some();
    let Ok((next, effects)) = step_under_gate(
        &current_wait,
        gate,
        GateWaitEvent::DeliverEnding {
            authority,
            link,
            request,
        },
    ) else {
        return ClaimEndingResult {
            reply: Some(DeliverEndingReply::NotHeld {}),
            claimed_wait: None,
            commands: Vec::new(),
        };
    };

    if let Some(entry) = state.waits.get_mut(&waiting_request) {
        entry.wait = next;
    }

    let mut reply = None;
    let mut commands = Vec::new();
    for effect in effects {
        match effect {
            WaitEffect::EndingReply {
                authority,
                link,
                reply: candidate_reply,
            } => {
                let candidate =
                    WaitEffect::<WaitingRequestId, Connection, Enrollment>::EndingReply {
                        authority,
                        link,
                        reply: candidate_reply,
                    };
                if state
                    .run
                    .as_ref()
                    .is_some_and(|active| may_enqueue(&active.gate, &candidate))
                {
                    reply = Some(candidate_reply);
                }
            }
            other @ (WaitEffect::Raise { .. }
            | WaitEffect::Stop { .. }
            | WaitEffect::EndingConflict { .. }
            | WaitEffect::StopReconciled(_)
            | WaitEffect::StopNotVisible { .. }
            | WaitEffect::RunRefused(_)
            | WaitEffect::Submit { .. }
            | WaitEffect::ReleaseBinding { .. }
            | WaitEffect::WriterResolved { .. }) => {
                apply_single_wait_effect_locked(state, &waiting_request, other, ctx, &mut commands);
            }
        }
    }
    if matches!(
        reply,
        Some(DeliverEndingReply::Received {} | DeliverEndingReply::StopOwed {})
    ) && let Some(entry) = state.waits.get_mut(&waiting_request)
    {
        entry.raise_retry = crate::approval_retry::CallRetry::Ready;
    }
    publish_single_due_locked(state, &waiting_request, &mut commands);
    let claimed_wait = (!was_claimed)
        .then(|| {
            state
                .waits
                .get(&waiting_request)
                .and_then(|entry| entry.wait.claimed_reply().map(|_| waiting_request.clone()))
        })
        .flatten();
    state.prune_if_forgettable(&waiting_request);

    ClaimEndingResult {
        reply,
        claimed_wait,
        commands,
    }
}

/// Takes final permit, commits StartWrite, submits synchronously inline under the authority lock,
/// and feeds WriteFinished back into the wait machine.
pub(crate) fn submit_claimed_locked<Enrollment, Connection, Association, H>(
    state: &mut CustodyState<Enrollment, Connection, Association>,
    waiting_request: &WaitingRequestId,
    ctx: &StepContext<'_, H>,
) where
    Enrollment: Clone + Eq,
    Connection: Clone + Eq,
    H: ApprovalHarnessPort,
{
    let Some((responder, reply, local_refusal_override)) =
        state.waits.get(waiting_request).and_then(|entry| {
            entry.wait.claimed_reply().map(|(responder, reply)| {
                (
                    responder.clone(),
                    reply.clone(),
                    entry.local_refusal_override,
                )
            })
        })
    else {
        return;
    };

    let Some(reply_kind) =
        reply_kind_from_provider_reply(ctx.values, reply.clone(), local_refusal_override)
    else {
        return;
    };

    let mut ignored_commands = Vec::new();
    let _ = apply_wait_event_locked(
        state,
        waiting_request,
        WaitEvent::TakeFinalPermit {
            responder: responder.clone(),
            reply: reply.clone(),
        },
        ctx,
        &mut ignored_commands,
    );

    let started = {
        let Some(entry) = state.waits.get_mut(waiting_request) else {
            return;
        };
        let Ok((next, effects)) =
            WaitingRequest::<WaitingRequestId, Connection, Enrollment>::transition(
                &entry.wait,
                WaitEvent::StartWrite {
                    responder: responder.clone(),
                    reply,
                },
            )
        else {
            return;
        };
        entry.wait = next;
        entry.writer_started = true;
        effects
            .into_iter()
            .any(|effect| matches!(effect, WaitEffect::Submit { .. }))
    };

    if !started {
        return;
    }

    let submission = ctx
        .values
        .started_reply_submission(responder.clone(), reply_kind);
    let outcome = ctx.harness.submit_started_reply(submission);
    let writer_outcome = submission_to_writer_outcome(outcome.kind());

    apply_wait_event_locked(
        state,
        waiting_request,
        WaitEvent::WriteFinished {
            responder,
            outcome: writer_outcome,
        },
        ctx,
        &mut ignored_commands,
    );
    state.prune_if_forgettable(waiting_request);
}

pub(crate) fn attempt_settled_locked<Enrollment, Connection, Association, H>(
    state: &mut CustodyState<Enrollment, Connection, Association>,
    waiting_request: &WaitingRequestId,
    call: CallKey<Connection>,
    disposition: LinkAttemptDisposition,
    now: router_clock::ClockInstant,
    ctx: &StepContext<'_, H>,
) -> Vec<PendingWireCommand<Enrollment, Connection>>
where
    Enrollment: Clone + Eq,
    Connection: Clone + Eq,
    H: ApprovalHarnessPort,
{
    let on_ready_link = state
        .run
        .as_ref()
        .and_then(|run| run.gate.ready_link())
        .is_some_and(|ready| ready == &call.link);
    if let Some(entry) = state.waits.get_mut(waiting_request) {
        let invalid = matches!(disposition, LinkAttemptDisposition::InvalidCall);
        let failed = !matches!(disposition, LinkAttemptDisposition::Answered(_));
        // A lapse ends its own connection. The next one is what the call waits for,
        // so a lapse of an earlier connection must not hold the call on this one.
        let wait_for_link = invalid
            || (on_ready_link && matches!(disposition, LinkAttemptDisposition::AuthorityLapsed));
        let attempt = entry
            .raise_retry
            .settled(&call, now, failed, wait_for_link)
            .map(|settled| ("raise", settled))
            .or_else(|| {
                entry
                    .stop_retry
                    .settled(&call, now, failed, wait_for_link)
                    .map(|settled| ("stop", settled))
            });
        if failed && let Some((kind, settled)) = attempt {
            let request_id = entry.request_id.as_ref().map(|id| id.as_str());
            if invalid {
                tracing::error!(request_id, kind, number = ?settled.number, "invalid approval call");
            } else {
                tracing::warn!(request_id, kind, number = ?settled.number, cause = ?disposition, "approval call missed");
                if settled.waiting_for_event {
                    tracing::warn!(
                        request_id,
                        kind,
                        "waiting for the next renewal or connection"
                    );
                }
            }
        }
    }
    let mut commands = Vec::new();
    apply_wait_event_locked(
        state,
        waiting_request,
        WaitEvent::AttemptSettled { call, disposition },
        ctx,
        &mut commands,
    );
    submit_claimed_locked(state, waiting_request, ctx);
    // A Raise may have made a different duty (Stop) eligible immediately.
    publish_single_due_locked(state, waiting_request, &mut commands);
    state.prune_if_forgettable(waiting_request);
    commands
}
