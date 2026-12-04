//! Run-gate transitions, due-call publication, connection retirement, and wait effect execution.

use state_machine_core::StateMachine as _;
use switchboard_approval_holder::waiting_request::{
    WaitEffect, WaitEvent, WaitingRequest,
    gate_access::{GateWaitEvent, may_enqueue, step_under_gate},
};
use switchboard_approval_ports::{ApprovalHarnessPort, CustodyApprovalValues, WaitingRequestId};
use switchboard_run_gate::{LinkAttempt, RunGate, RunGateEffect, RunGateEvent};

use crate::{
    ports::{CustodyObserver, RecordedEndingConflict},
    state::{CustodyState, PendingWireCommand},
};

pub(crate) struct StepContext<'a, H> {
    pub(crate) harness: &'a H,
    pub(crate) values: &'a CustodyApprovalValues,
    pub(crate) observer: &'a dyn CustodyObserver,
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

    let Ok((next_gate, effects)) = RunGate::transition(&state.gate, event) else {
        return (false, Vec::new());
    };
    state.gate = next_gate;

    let mut commands = Vec::new();
    if let Some(link) = lost_link {
        retire_connection_on_waits_locked(state, &link, ctx, &mut commands);
    }

    for effect in effects {
        match effect {
            RunGateEffect::Register { call, request } => {
                commands.push(PendingWireCommand::Register {
                    authority: state.authority.clone(),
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

    if state.gate.ready_link().is_some() {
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
    let Some(link) = state.gate.ready_link().cloned() else {
        return;
    };
    let Some(current_wait) = state
        .waits
        .get(waiting_request)
        .map(|entry| entry.wait.clone())
    else {
        return;
    };
    let call = state.next_call_key(link);
    let authority = state.authority.clone();
    let Ok((next, effects)) = step_under_gate(
        &current_wait,
        &state.gate,
        GateWaitEvent::Publish { authority, call },
    ) else {
        return;
    };
    if let Some(entry) = state.waits.get_mut(waiting_request) {
        entry.wait = next;
    }
    for effect in effects {
        if !may_enqueue(&state.gate, &effect) {
            continue;
        }
        match effect {
            WaitEffect::Raise {
                call,
                authority,
                request,
            } => commands.push(PendingWireCommand::Raise {
                waiting_request: waiting_request.clone(),
                authority,
                call,
                request: Box::new(request),
            }),
            WaitEffect::Stop {
                call,
                authority,
                request,
            } => commands.push(PendingWireCommand::Stop {
                waiting_request: waiting_request.clone(),
                authority,
                call,
                request: Box::new(request),
            }),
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
