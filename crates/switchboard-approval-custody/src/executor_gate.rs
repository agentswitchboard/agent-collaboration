//! Run-gate transitions, due-call publication, connection retirement, and wait effect execution.

use state_machine_core::{StateMachine as _, StateTag as _};
use switchboard_approval_holder::waiting_request::{
    LinkAttemptDisposition, WaitEffect, WaitEvent, WaitState, WaitingRequest,
    gate_access::{GateWaitEvent, may_enqueue, step_under_gate},
};
use switchboard_approval_ports::{ApprovalHarnessPort, CustodyApprovalValues, WaitingRequestId};
use switchboard_run_gate::{
    LinkAttempt, RunAuthority, RunGate, RunGateEffect, RunGateEvent, RunGateState,
};

use crate::{
    ports::{ApprovalLinkPort, CustodyObserver, LinkDispatch, RecordedEndingConflict},
    state::{ActiveRun, CustodyState, DueWaitForce, PendingWireCommand, WaitEntry, build_raise},
};

pub(crate) struct StepContext<'a, H> {
    pub(crate) harness: &'a H,
    pub(crate) values: &'a CustodyApprovalValues,
    pub(crate) observer: &'a dyn CustodyObserver,
}

pub(crate) fn begin_run_authority_locked<Enrollment, Connection, Association, H>(
    state: &mut CustodyState<Enrollment, Connection, Association>,
    authority: RunAuthority<Enrollment>,
    ctx: &StepContext<'_, H>,
) -> Vec<PendingWireCommand<Enrollment, Connection>>
where
    Enrollment: Clone + Eq,
    Connection: Clone + Eq,
    H: ApprovalHarnessPort,
{
    if let Some(current) = &state.run
        && current.authority == authority
        && !current.gate.is_terminal()
    {
        return Vec::new();
    }
    let mut commands = Vec::new();
    if state.run.is_some() {
        fence_all_waits_locked(state, ctx, &mut commands);
    }
    let router_run = authority.router_run.clone();
    state.run = Some(ActiveRun {
        gate: RunGateState::new(authority.clone()),
        authority,
    });
    let pending = std::mem::take(&mut state.awaiting_run);
    for ask in pending {
        let raise = build_raise(
            ask.request_id.clone(),
            ask.central_session_id,
            router_run.clone(),
            ask.offer,
        );
        match WaitState::bound(raise, ask.waiting_request.clone()) {
            Ok(wait) => {
                state.insert_wait(
                    ask.waiting_request.clone(),
                    WaitEntry::new(wait, Some(ask.request_id.clone()), None)
                        .awaiting_force(ask.link.clone()),
                );
                state.forces_due.push(DueWaitForce {
                    waiting_request: ask.waiting_request,
                    private_ref: ask.request_id,
                    session: ask.session,
                    link: ask.link,
                    router_run: router_run.clone(),
                });
            }
            Err(_) => {
                ctx.harness.revoke_wait_binding(
                    ctx.values.revoke_wait_binding(ask.waiting_request.clone()),
                );
                let release = ctx.harness.release_unstarted_wait(
                    ctx.values
                        .release_unstarted_wait(ask.waiting_request.clone()),
                );
                ctx.observer
                    .on_unstarted_release(&ask.waiting_request, release.kind());
            }
        }
    }
    commands
}

pub(crate) fn run_gate_event_locked<Enrollment, Connection, Association, H>(
    state: &mut CustodyState<Enrollment, Connection, Association>,
    event: RunGateEvent<Enrollment, Connection>,
    ctx: &StepContext<'_, H>,
) -> (bool, Vec<PendingWireCommand<Enrollment, Connection>>)
where
    Enrollment: Clone + Eq,
    Connection: Clone + Eq,
    H: ApprovalHarnessPort,
{
    let Some(active) = state.run.as_mut() else {
        return (false, Vec::new());
    };
    let lost_link = match &event {
        RunGateEvent::ConnectionLost { link } => Some(link.clone()),
        RunGateEvent::DialStarted { .. }
        | RunGateEvent::Welcome { .. }
        | RunGateEvent::PublishRegistration { .. }
        | RunGateEvent::RegistrationReply { .. }
        | RunGateEvent::RegistrationFailed { .. }
        | RunGateEvent::HolderAuthorityRefused(_)
        | RunGateEvent::AuthenticatedEnrollmentEnded { .. } => None,
    };

    let Ok((next_gate, effects)) = RunGate::transition(&active.gate, event) else {
        return (false, Vec::new());
    };
    active.gate = next_gate;
    let authority = active.authority.clone();
    let is_ready = active.gate.ready_link().is_some();

    let mut commands = Vec::new();
    if let Some(link) = lost_link {
        retire_connection_on_waits_locked(state, &link, ctx, &mut commands);
    }

    for effect in effects {
        match effect {
            RunGateEffect::Register { call, request } => {
                commands.push(PendingWireCommand::Register {
                    authority: authority.clone(),
                    call,
                    request,
                });
            }
            RunGateEffect::RetireConnection { link } => {
                retire_connection_on_waits_locked(state, &link, ctx, &mut commands);
                commands.push(PendingWireCommand::RetireConnection { link });
            }
            RunGateEffect::FenceWaits { .. } => {
                fence_all_waits_locked(state, ctx, &mut commands);
            }
        }
    }

    if is_ready {
        publish_all_due_locked(state, &mut commands);
    }
    (true, commands)
}

pub(crate) fn publish_all_due_locked<Enrollment, Connection, Association>(
    state: &mut CustodyState<Enrollment, Connection, Association>,
    commands: &mut Vec<PendingWireCommand<Enrollment, Connection>>,
) where
    Enrollment: Clone + Eq,
    Connection: Clone + Eq,
{
    let ids: Vec<_> = state.wait_order.iter().cloned().collect();
    for waiting_request in ids {
        publish_single_due_locked(state, &waiting_request, commands);
    }
}

pub(crate) fn publish_single_due_locked<Enrollment, Connection, Association>(
    state: &mut CustodyState<Enrollment, Connection, Association>,
    waiting_request: &WaitingRequestId,
    commands: &mut Vec<PendingWireCommand<Enrollment, Connection>>,
) where
    Enrollment: Clone + Eq,
    Connection: Clone + Eq,
{
    let is_ready = state
        .run
        .as_ref()
        .is_some_and(|active| !active.gate.is_terminal() && active.gate.ready_link().is_some());
    // A wait reaches the link only once the log's record of it is forced (R49).
    if is_ready
        && state
            .waits
            .get(waiting_request)
            .is_some_and(WaitEntry::may_reach_link)
    {
        commands.push(PendingWireCommand::PublishWait {
            waiting_request: waiting_request.clone(),
        });
    }
}

pub(crate) enum PublishDispatchOutcome<Connection> {
    Dispatched,
    CapacityFull,
    Immediate {
        call: switchboard_run_gate::CallKey<Connection>,
        disposition: LinkAttemptDisposition,
    },
}

/// Steps `WaitingRequest::Publish` and invokes the link synchronously under the SAME custody lock
/// so `LinkDispatch::CapacityFull` atomically rolls back `entry.wait` and `next_call_attempt`
/// without appending any phantom call key to `published_attempts`.
pub(crate) fn try_publish_and_dispatch_locked<L, Association>(
    state: &mut CustodyState<L::Enrollment, L::Connection, Association>,
    waiting_request: &WaitingRequestId,
    link_port: &L,
) -> PublishDispatchOutcome<L::Connection>
where
    L: ApprovalLinkPort,
{
    let Some((ready_link, authority)) = state.run.as_ref().and_then(|active| {
        (!active.gate.is_terminal())
            .then(|| active.gate.ready_link().cloned())
            .flatten()
            .map(|link| (link, active.authority.clone()))
    }) else {
        return PublishDispatchOutcome::Dispatched;
    };
    let Some((prev_wait, prev_last_raise, prev_raise_blocked, raise_retry_blocked)) = state
        .waits
        .get(waiting_request)
        .filter(|entry| entry.may_reach_link())
        .map(|entry| {
            (
                entry.wait.clone(),
                entry.last_raise_call.clone(),
                entry.raise_retry_blocked_on.clone(),
                entry.raise_retry_blocked_on.as_ref() == Some(&ready_link),
            )
        })
    else {
        return PublishDispatchOutcome::Dispatched;
    };
    let prev_next_attempt = state.next_call_attempt;
    let call = state.peek_call_key(ready_link);
    let Some(gate) = state.run.as_ref().map(|active| &active.gate) else {
        return PublishDispatchOutcome::Dispatched;
    };
    let Ok((next, effects)) =
        step_under_gate(&prev_wait, gate, GateWaitEvent::Publish { authority, call })
    else {
        return PublishDispatchOutcome::Dispatched;
    };
    // Only block a same-link Raise retry; an owed Stop MUST still publish immediately on the live link.
    if raise_retry_blocked
        && effects
            .iter()
            .any(|effect| matches!(effect, WaitEffect::Raise { .. }))
    {
        return PublishDispatchOutcome::Dispatched;
    }

    enum WireCall<Enrollment, Connection> {
        Raise {
            authority: RunAuthority<Enrollment>,
            call: switchboard_run_gate::CallKey<Connection>,
            request: approval_request_protocol::Raise,
        },
        Stop {
            authority: RunAuthority<Enrollment>,
            call: switchboard_run_gate::CallKey<Connection>,
            request: approval_request_protocol::StopRequest,
        },
    }

    let mut wire_call = None;
    for effect in effects {
        if !may_enqueue(gate, &effect) {
            continue;
        }
        match effect {
            WaitEffect::Raise {
                authority,
                call,
                request,
            } => {
                wire_call = Some(WireCall::Raise {
                    authority,
                    call,
                    request,
                });
                break;
            }
            WaitEffect::Stop {
                authority,
                call,
                request,
            } => {
                wire_call = Some(WireCall::Stop {
                    authority,
                    call,
                    request,
                });
                break;
            }
            WaitEffect::EndingReply { .. }
            | WaitEffect::EndingConflict { .. }
            | WaitEffect::StopReconciled(_)
            | WaitEffect::StopNotVisible { .. }
            | WaitEffect::RunRefused(_)
            | WaitEffect::Submit { .. }
            | WaitEffect::ReleaseBinding { .. }
            | WaitEffect::WriterResolved { .. } => {}
        }
    }
    let Some(wire_call) = wire_call else {
        return PublishDispatchOutcome::Dispatched;
    };

    if let Some(entry) = state.waits.get_mut(waiting_request) {
        entry.wait = next;
        match &wire_call {
            WireCall::Raise { call, .. } => {
                entry.last_raise_call = Some(call.clone());
            }
            WireCall::Stop { .. } => {
                entry.raise_retry_blocked_on = None;
            }
        }
    }
    state.advance_call_attempt();

    let (call_key, dispatch) = match wire_call {
        WireCall::Raise {
            authority,
            call,
            request,
        } => {
            let dispatch =
                link_port.send_raise(waiting_request.clone(), authority, call.clone(), request);
            (call, dispatch)
        }
        WireCall::Stop {
            authority,
            call,
            request,
        } => {
            let dispatch =
                link_port.send_stop(waiting_request.clone(), authority, call.clone(), request);
            (call, dispatch)
        }
    };

    match dispatch {
        LinkDispatch::InFlight => PublishDispatchOutcome::Dispatched,
        LinkDispatch::CapacityFull => {
            if let Some(entry) = state.waits.get_mut(waiting_request) {
                entry.wait = prev_wait;
                entry.last_raise_call = prev_last_raise;
                entry.raise_retry_blocked_on = prev_raise_blocked;
            }
            state.next_call_attempt = prev_next_attempt;
            PublishDispatchOutcome::CapacityFull
        }
        LinkDispatch::Immediate(disposition) => PublishDispatchOutcome::Immediate {
            call: call_key,
            disposition,
        },
    }
}

fn retire_connection_on_waits_locked<Enrollment, Connection, Association, H>(
    state: &mut CustodyState<Enrollment, Connection, Association>,
    link: &LinkAttempt<Connection>,
    ctx: &StepContext<'_, H>,
    commands: &mut Vec<PendingWireCommand<Enrollment, Connection>>,
) where
    Enrollment: Clone + Eq,
    Connection: Clone + Eq,
    H: ApprovalHarnessPort,
{
    let ids: Vec<_> = state.wait_order.iter().cloned().collect();
    for waiting_request in ids {
        if let Some(entry) = state.waits.get_mut(&waiting_request) {
            if entry.raise_retry_blocked_on.as_ref() == Some(link) {
                entry.raise_retry_blocked_on = None;
            }
            if entry
                .last_raise_call
                .as_ref()
                .is_some_and(|call| &call.link == link)
            {
                entry.last_raise_call = None;
            }
        }
        apply_wait_event_locked(
            state,
            &waiting_request,
            WaitEvent::ConnectionRetired { link: link.clone() },
            ctx,
            commands,
        );
        state.prune_if_forgettable(&waiting_request);
    }
}

fn fence_all_waits_locked<Enrollment, Connection, Association, H>(
    state: &mut CustodyState<Enrollment, Connection, Association>,
    ctx: &StepContext<'_, H>,
    commands: &mut Vec<PendingWireCommand<Enrollment, Connection>>,
) where
    Enrollment: Clone + Eq,
    Connection: Clone + Eq,
    H: ApprovalHarnessPort,
{
    let ids: Vec<_> = state.wait_order.iter().cloned().collect();
    for waiting_request in ids {
        apply_wait_event_locked(
            state,
            &waiting_request,
            WaitEvent::AuthorityEnded,
            ctx,
            commands,
        );
        state.prune_if_forgettable(&waiting_request);
    }
}

pub(crate) fn apply_wait_event_locked<Enrollment, Connection, Association, H>(
    state: &mut CustodyState<Enrollment, Connection, Association>,
    waiting_request: &WaitingRequestId,
    event: WaitEvent<WaitingRequestId, Connection>,
    ctx: &StepContext<'_, H>,
    commands: &mut Vec<PendingWireCommand<Enrollment, Connection>>,
) -> bool
where
    Enrollment: Clone + Eq,
    Connection: Clone + Eq,
    H: ApprovalHarnessPort,
{
    let Some(current_wait) = state
        .waits
        .get(waiting_request)
        .map(|entry| entry.wait.clone())
    else {
        return false;
    };
    let Ok((next, effects)) =
        WaitingRequest::<WaitingRequestId, Connection, Enrollment>::transition(
            &current_wait,
            event,
        )
    else {
        return false;
    };
    if let Some(entry) = state.waits.get_mut(waiting_request) {
        entry.wait = next;
    }
    for effect in effects {
        apply_single_wait_effect_locked(state, waiting_request, effect, ctx, commands);
    }
    true
}

pub(crate) fn apply_single_wait_effect_locked<Enrollment, Connection, Association, H>(
    state: &mut CustodyState<Enrollment, Connection, Association>,
    waiting_request: &WaitingRequestId,
    effect: WaitEffect<WaitingRequestId, Connection, Enrollment>,
    ctx: &StepContext<'_, H>,
    commands: &mut Vec<PendingWireCommand<Enrollment, Connection>>,
) where
    Enrollment: Clone + Eq,
    Connection: Clone + Eq,
    H: ApprovalHarnessPort,
{
    match effect {
        WaitEffect::EndingConflict { request_id, reason } => {
            let conflict = RecordedEndingConflict { request_id, reason };
            state.record_conflict(conflict.clone());
            ctx.observer.on_ending_conflict(conflict);
        }
        WaitEffect::StopReconciled(ending) => {
            ctx.observer.on_stop_reconciled(waiting_request, ending);
        }
        WaitEffect::StopNotVisible {
            request_id,
            contents_digest,
        } => {
            ctx.observer
                .on_stop_not_visible(&request_id, &contents_digest);
        }
        WaitEffect::RunRefused(matched) => {
            let (_, gate_commands) =
                run_gate_event_locked(state, RunGateEvent::HolderAuthorityRefused(matched), ctx);
            commands.extend(gate_commands);
        }
        WaitEffect::ReleaseBinding { responder } => {
            let writer_started = state
                .waits
                .get(waiting_request)
                .is_some_and(|entry| entry.writer_started);
            ctx.harness
                .revoke_wait_binding(ctx.values.revoke_wait_binding(responder.clone()));
            if !writer_started {
                let release = ctx
                    .harness
                    .release_unstarted_wait(ctx.values.release_unstarted_wait(responder));
                ctx.observer
                    .on_unstarted_release(waiting_request, release.kind());
            }
        }
        WaitEffect::WriterResolved { responder, outcome } => {
            ctx.observer.on_writer_resolved(&responder, outcome);
        }
        WaitEffect::Raise { .. }
        | WaitEffect::Stop { .. }
        | WaitEffect::EndingReply { .. }
        | WaitEffect::Submit { .. } => {}
    }
}
