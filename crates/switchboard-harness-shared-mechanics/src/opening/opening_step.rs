#![deny(clippy::wildcard_enum_match_arm)]

//! The transition selected by the opening declaration.

#[path = "opening_edge.rs"]
mod edge;
use edge::edge;
#[path = "opening_receipt.rs"]
mod receipt;
use receipt::{lose_route, lost_receipt, resolve_after_loss, stop_writer};

use super::super::OpeningAdapter;
use super::super::{LifecycleRoute, OpeningOffer};
use super::{
    Command, CreateStart, DeferredRestore, Edge, Effect, HeldCreate, HeldRestore, LostReceipt,
    OpenCreateRequest, OpenRestoreRequest, OpeningInstance, OpeningPhase, OpeningPolicy,
    OpeningState, PendingCreate, PendingSetter, ReaderEnd, ReaderHandoff, Release, RestoreDecision,
    RestoreMilestone, RestoreStart, RoutedRestore, RunResources, SetterPlan, SetterWrite,
    StateMachine, StepFault, StoppedReceipt,
};
use switchboard_harness_contracts::{CloseFact, LifecycleRefusal, TransportRun};

type Step<A> = Result<(Option<OpeningState<A>>, Effect<A>), (OpeningState<A>, Command<A>)>;

pub(super) fn step<A: OpeningAdapter>(
    state: OpeningState<A>,
    command: Command<A>,
    instance: &OpeningInstance,
    taken: bool,
) -> Step<A> {
    let from = state.phase();
    let Some(edge) = edge(&state, &command, taken) else {
        return Err((state, command));
    };
    let Ok((declared, _)) = OpeningPolicy::transition(&from, edge) else {
        return Err((state, command));
    };
    let (command, signal) = match command {
        Command::RestoreProgress(payload, signal)
            if edge != Edge::DeferRestore && edge != Edge::RestoreAfterLocalLoss =>
        {
            (Command::RestoreProgress(payload, None), signal)
        }
        other @ Command::OpenCreate(_)
        | other @ Command::OpenRestore(_)
        | other @ Command::WriterAccepted
        | other @ Command::WriterRefused
        | other @ Command::Created(_)
        | other @ Command::OpenFailed
        | other @ Command::WorkerExited
        | other @ Command::Configure(_)
        | other @ Command::Configured(_)
        | other @ Command::ConfigureClosed
        | other @ Command::AcceptSettings(..)
        | other @ Command::PutSettingBack { .. }
        | other @ Command::SetterReserved(..)
        | other @ Command::SetterDone(_)
        | other @ Command::Activate { .. }
        | other @ Command::ActivationFailed
        | other @ Command::ReaderAccepted
        | other @ Command::ReaderStopped(_)
        | other @ Command::RestoreProgress(..)
        | other @ Command::CloseAsked(_)
        | other @ Command::CloseOffered(..)
        | other @ Command::CloseSettled(_)
        | other @ Command::AdmitAgain(_)
        | other @ Command::ReadmitResult(..)
        | other @ Command::Retire
        | other @ Command::WriterStopped
        | other @ Command::ConnectionRetired
        | other @ Command::RouteRemoved(_) => (other, None),
    };
    let previous_run = state.run().cloned();
    let previous_offer = state.offer().cloned();
    let (next, effect) = match apply_edge(state, command, instance, edge, taken) {
        Ok(value) => value,
        Err((state, Command::RestoreProgress(payload, None))) => {
            return Err((state, Command::RestoreProgress(payload, signal)));
        }
        Err(value) => return Err(value),
    };
    let effect = if let Some(signal) = signal {
        Effect::DropSignal(signal, Box::new(effect))
    } else {
        effect
    };
    let (next, effect) = DeclaredOutcome {
        phase: from,
        edge,
        declared,
        instance,
        previous_run,
        previous_offer,
    }
    .validate(next, effect);
    match (next, effect) {
        (Some(origin), Effect::Rollback(Some(DeferredRestore { milestone, outcome }))) => {
            match step(
                origin,
                Command::RestoreProgress(milestone, None),
                instance,
                false,
            ) {
                Ok((next, Effect::Release(release))) => Ok((
                    next,
                    Effect::ResolveRestore {
                        outcome,
                        decision: RestoreDecision::Continue,
                        release: Some(release),
                    },
                )),
                Ok((next, Effect::None)) => Ok((
                    next,
                    Effect::ResolveRestore {
                        outcome,
                        decision: RestoreDecision::Continue,
                        release: None,
                    },
                )),
                Ok((next, fault @ Effect::Fault(_))) => {
                    Ok((next, Effect::DropSignal(outcome, Box::new(fault))))
                }
                Ok((next, other)) => Ok((
                    next,
                    Effect::ReleaseBefore(
                        Box::new(other),
                        Box::new(Effect::ResolveRestore {
                            outcome,
                            decision: RestoreDecision::Superseded,
                            release: None,
                        }),
                    ),
                )),
                Err((origin, command)) => Ok((
                    Some(origin),
                    Effect::DiscardAfter(
                        Box::new(command),
                        Box::new(Effect::ResolveRestore {
                            outcome,
                            decision: RestoreDecision::Superseded,
                            release: None,
                        }),
                    ),
                )),
            }
        }
        (next, effect) => Ok((next, effect)),
    }
}

struct DeclaredOutcome<'a> {
    phase: OpeningPhase,
    edge: Edge,
    declared: OpeningPhase,
    instance: &'a OpeningInstance,
    previous_run: Option<super::RunResources>,
    previous_offer: Option<OpeningOffer>,
}

impl DeclaredOutcome<'_> {
    fn validate<A: OpeningAdapter>(
        self,
        next: Option<OpeningState<A>>,
        effect: Effect<A>,
    ) -> (Option<OpeningState<A>>, Effect<A>) {
        let actual = next.as_ref().map(OpeningState::phase);
        let matches = actual.map_or(
            matches!(
                self.declared,
                OpeningPhase::Terminal | OpeningPhase::RetiredAwaitingReply
            ),
            |actual| actual == self.declared,
        );
        if matches {
            return (next, effect);
        }
        (
            None,
            Effect::Fault(Box::new(StepFault {
                phase: self.phase,
                edge: self.edge,
                declared: self.declared,
                actual,
                instance: self.instance.clone(),
                previous_run: self.previous_run,
                previous_offer: self.previous_offer,
                rejected: next.map(|state| Release::new(self.instance, state, true)),
                effect,
            })),
        )
    }
}

fn store<A: OpeningAdapter>(state: OpeningState<A>, effect: Effect<A>) -> Step<A> {
    Ok((Some(state), effect))
}

fn finish<A: OpeningAdapter>(state: OpeningState<A>, instance: &OpeningInstance) -> Step<A> {
    Ok((None, Effect::Release(Release::new(instance, state, true))))
}

fn apply_edge<A: OpeningAdapter>(
    state: OpeningState<A>,
    command: Command<A>,
    instance: &OpeningInstance,
    edge: Edge,
    taken: bool,
) -> Step<A> {
    use OpeningState as State;
    match (state, command) {
        (State::Vacant { .. }, Command::OpenCreate(request)) => {
            let OpenCreateRequest {
                setup,
                requested,
                stopped,
            } = *request;
            let offer = OpeningOffer::default();
            store(
                State::OfferingCreate {
                    offer: offer.clone(),
                    pending: PendingCreate {
                        requested: Box::new(requested),
                        stopped: stopped.clone(),
                    },
                },
                Effect::OfferCreate(Box::new(CreateStart {
                    setup,
                    offer,
                    stopped,
                })),
            )
        }
        (State::Vacant { .. }, Command::OpenRestore(request)) => {
            let OpenRestoreRequest {
                request,
                owner,
                stopped,
            } = *request;
            let offer = OpeningOffer::default();
            let resources = RunResources {
                route: LifecycleRoute::new(TransportRun {
                    incarnation: owner.incarnation,
                    generation: request.run.generation,
                }),
                stopped,
            };
            store(
                State::OfferingRestore {
                    offer: offer.clone(),
                    run: resources.clone(),
                },
                Effect::OfferRestore(Box::new(RestoreStart {
                    request,
                    offer,
                    resources,
                })),
            )
        }
        (State::OfferingCreate { pending, .. }, Command::WriterAccepted) => {
            store(State::AwaitingCreate(pending), Effect::None)
        }
        (State::OfferingRestore { run, .. }, Command::WriterAccepted) => {
            store(State::AwaitingRestore(run), Effect::None)
        }
        (
            state @ (State::StoppedAwaitingReply(_)
            | State::RouteLost {
                receipt: LostReceipt::Open(_),
                ..
            }),
            Command::WriterAccepted,
        ) => store(state, Effect::None),
        (State::AwaitingCreate(pending), Command::Created(session)) => store(
            State::HeldCreate(HeldCreate {
                session,
                requested: pending.requested,
            }),
            Effect::None,
        ),
        (State::HeldCreate(held), Command::Configure(stopped)) => store(
            State::ConfiguringCreate(stopped),
            Effect::Configure {
                session: held.session,
                requested: held.requested,
            },
        ),
        (State::ConfiguringCreate(_), Command::Configured(session)) => {
            store(State::ConfiguredCreate(session), Effect::None)
        }
        (State::ConfiguredCreate(mut session), Command::AcceptSettings(accepted, notices)) => {
            let report = A::accept_catalogue(&mut session, accepted, notices);
            store(
                State::ConfiguredCreate(session),
                Effect::Settings(Box::new(report)),
            )
        }
        (State::HeldRestore(mut restore), Command::AcceptSettings(accepted, notices)) => {
            let report = A::accept_catalogue(&mut restore.held.session, accepted, notices);
            let setters = std::mem::take(&mut restore.held.setters);
            store(
                State::PreparedRestore(restore),
                withdraw_setters(setters, Effect::Settings(Box::new(report))),
            )
        }
        (State::HeldRestore(mut restore), Command::PutSettingBack { attempt, session }) => {
            let restore_attempt = attempt.restore;
            let setting = attempt.setting;
            let plan = if setting.change.generation == restore_attempt.generation {
                A::plan_setting_put_back(
                    session,
                    *attempt,
                    restore.held.accepted_mode_fallback.clone(),
                )
            } else {
                Err(LifecycleRefusal::AttemptMismatch)
            };
            let wire = match plan {
                Ok(wire) => wire,
                Err(reason) => {
                    return store(State::HeldRestore(restore), Effect::RefuseSetter(reason));
                }
            };
            let claim = OpeningOffer::default();
            restore.held.setters.push(PendingSetter {
                claim: claim.clone(),
                plan: Some(SetterPlan {
                    restore: restore_attempt,
                    setting,
                    wire,
                }),
            });
            store(State::HeldRestore(restore), Effect::ReserveSetter(claim))
        }
        (State::HeldRestore(mut restore), Command::SetterReserved(claim, reply)) => {
            let plan = restore
                .held
                .setters
                .iter_mut()
                .find(|pending| pending.claim.is_same_as(&claim))
                .and_then(|pending| pending.plan.take());
            let Some(SetterPlan {
                restore: run,
                setting,
                wire,
            }) = plan
            else {
                return Err((
                    State::HeldRestore(restore),
                    Command::SetterReserved(claim, reply),
                ));
            };
            let route = restore.run.route.clone();
            store(
                State::HeldRestore(restore),
                Effect::WriteSetter(Box::new(SetterWrite {
                    route,
                    restore: run,
                    setting,
                    plan: wire,
                    reply,
                })),
            )
        }
        (State::HeldRestore(mut restore), Command::SetterDone(claim)) => {
            let Some(index) = restore
                .held
                .setters
                .iter()
                .position(|pending| pending.claim.is_same_as(&claim))
            else {
                return Err((State::HeldRestore(restore), Command::SetterDone(claim)));
            };
            let offer = restore.held.setters.swap_remove(index);
            store(
                State::HeldRestore(restore),
                withdraw_setters(vec![offer], Effect::None),
            )
        }

        (State::ConfiguredCreate(session), Command::Activate { run, created: true }) => {
            let work = ReaderHandoff {
                session,
                skills: None,
                run: run.clone(),
                install_route: true,
            };
            store(State::StartingReader(run), Effect::StartReader(work))
        }
        (State::PreparedRestore(restore), Command::Activate { created: false, .. }) => {
            let HeldRestore {
                session, skills, ..
            } = *restore.held;
            let run = restore.run;
            let work = ReaderHandoff {
                session,
                skills,
                run: run.clone(),
                install_route: false,
            };
            store(State::StartingReader(run), Effect::StartReader(work))
        }
        (State::StartingReader(run), Command::ReaderAccepted) if !run.route.is_removed() => {
            store(State::Active(run), Effect::None)
        }
        (
            State::OfferingClose {
                origin,
                attempt,
                offer,
                deferred: None,
            },
            Command::RestoreProgress(milestone, Some(outcome)),
        ) => store(
            State::OfferingClose {
                origin,
                attempt,
                offer,
                deferred: Some(DeferredRestore { milestone, outcome }),
            },
            Effect::Deferred,
        ),
        (
            State::AwaitingRestore(run),
            Command::RestoreProgress(RestoreMilestone::Loaded(held), _),
        ) => store(
            State::PublishingReplay(RoutedRestore { run, held }),
            Effect::None,
        ),
        (
            State::AwaitingRestore(run),
            Command::RestoreProgress(RestoreMilestone::Resumed(held), _),
        ) => store(
            State::HeldRestore(RoutedRestore { run, held }),
            Effect::None,
        ),
        (
            State::PublishingReplay(restore),
            Command::RestoreProgress(RestoreMilestone::ReplayAdmitted, _),
        ) => store(State::HeldRestore(restore), Effect::None),
        (state @ State::ClosingRestore { .. }, command @ Command::RestoreProgress(_, _))
            if edge == Edge::LateOpenReply =>
        {
            store(state, Effect::Discarded(Box::new(command)))
        }
        (state, Command::RestoreProgress(milestone, signal))
            if edge == Edge::RestoreAfterLocalLoss =>
        {
            resolve_after_loss(state, instance, milestone, signal)
        }
        (
            State::RouteLost {
                run,
                receipt: LostReceipt::Open(_),
            },
            command @ Command::RestoreProgress(RestoreMilestone::Failed, _),
        ) => store(
            State::RouteLost {
                run,
                receipt: LostReceipt::None,
            },
            Effect::DiscardAfter(Box::new(command), Box::new(Effect::None)),
        ),
        (
            state,
            Command::RestoreProgress(
                RestoreMilestone::Failed
                | RestoreMilestone::WorkerExited
                | RestoreMilestone::ReplayRejected,
                _,
            ),
        ) => finish(state, instance),
        (mut origin, Command::CloseAsked(close)) => {
            let Some(route) = origin.run().map(|run| run.route.clone()) else {
                return Err((origin, Command::CloseAsked(close)));
            };
            let offer = OpeningOffer::default();
            let setters = match &mut origin {
                State::HeldRestore(restore) => std::mem::take(&mut restore.held.setters),
                State::Vacant { .. }
                | State::OfferingCreate { .. }
                | State::AwaitingCreate(_)
                | State::HeldCreate(_)
                | State::ConfiguringCreate(_)
                | State::ConfiguredCreate(_)
                | State::OfferingRestore { .. }
                | State::AwaitingRestore(_)
                | State::PublishingReplay(_)
                | State::PreparedRestore(_)
                | State::StartingReader(_)
                | State::Active(_)
                | State::OfferingClose { .. }
                | State::ClosingRestore { .. }
                | State::ClosingLive { .. }
                | State::CloseRefusedLive { .. }
                | State::Readmitting { .. }
                | State::RouteLost { .. }
                | State::StoppedAwaitingReply(_) => Vec::new(),
            };
            store(
                State::OfferingClose {
                    origin: Box::new(origin),
                    attempt: close.attempt,
                    offer: offer.clone(),
                    deferred: None,
                },
                withdraw_setters(setters, Effect::CloseOffer(route, offer)),
            )
        }
        (
            State::OfferingClose {
                origin,
                attempt,
                offer,
                deferred,
            },
            command @ Command::CloseOffered(_, true),
        ) => {
            let Some(run) = origin.run().cloned() else {
                return Err((
                    State::OfferingClose {
                        origin,
                        attempt,
                        offer,
                        deferred,
                    },
                    command,
                ));
            };
            let state = if edge == Edge::CloseAcceptedLive {
                State::ClosingLive { run, attempt }
            } else {
                State::ClosingRestore { run, attempt }
            };
            store(
                state,
                Effect::CloseConfirmed(Release::new(instance, *origin, false), deferred),
            )
        }
        (
            State::OfferingClose {
                origin, deferred, ..
            },
            Command::CloseOffered(_, false),
        ) => store(*origin, Effect::Rollback(deferred)),
        (
            State::ClosingLive { run, attempt },
            Command::CloseSettled(CloseFact::RefusedStillLive { .. }),
        ) => store(State::CloseRefusedLive { run, attempt }, Effect::None),
        (State::CloseRefusedLive { run, attempt }, Command::AdmitAgain(_)) => {
            let route = run.route.clone();
            store(
                State::Readmitting { run, attempt },
                Effect::Readmit(route, attempt),
            )
        }
        (State::Readmitting { run, .. }, Command::ReadmitResult(..))
            if edge == Edge::Readmitted =>
        {
            store(State::Active(run), Effect::None)
        }
        (state, Command::WriterStopped) => stop_writer(state, instance, edge),
        (state, Command::ConnectionRetired) if edge == Edge::RetainReceiptAfterConnectionLoss => {
            store(state, Effect::None)
        }
        (state, Command::ConnectionRetired) if edge != Edge::ConnectionRetired => {
            stop_writer(state, instance, edge)
        }
        (state, Command::ReaderStopped(reason)) => end_reader(state, instance, reason, taken),
        (state, command @ (Command::RouteRemoved(_) | Command::ReadmitResult(..))) => {
            lose_route(state, instance, command, taken)
        }
        (state, command @ (Command::Configured(_) | Command::Created(_)))
            if edge == Edge::FinishOnStoppedWriter =>
        {
            let (next, effect) = finish(state, instance)?;
            Ok((
                next,
                Effect::DiscardAfter(Box::new(command), Box::new(effect)),
            ))
        }
        (
            state,
            Command::CloseSettled(_)
            | Command::Retire
            | Command::ConnectionRetired
            | Command::WriterRefused
            | Command::ActivationFailed
            | Command::WorkerExited
            | Command::OpenFailed
            | Command::ConfigureClosed,
        ) => finish(state, instance),
        (state, command) => Err((state, command)),
    }
}

fn end_reader<A: OpeningAdapter>(
    state: OpeningState<A>,
    instance: &OpeningInstance,
    reason: ReaderEnd,
    taken: bool,
) -> Step<A> {
    use OpeningState as State;
    let report_loss = match reason {
        ReaderEnd::Failed | ReaderEnd::HandoffClosed => true,
        ReaderEnd::Retired | ReaderEnd::Finished | ReaderEnd::IngressClosed => false,
    };
    let run = match &state {
        State::Active(_) => {
            return Ok((
                None,
                Effect::ReaderEnded {
                    release: Release::new(instance, state, true),
                    report_loss,
                },
            ));
        }
        State::ClosingLive { run, .. }
        | State::CloseRefusedLive { run, .. }
        | State::Readmitting { run, .. } => Some(run),
        State::OfferingClose { origin, .. } => origin.live_reader(),
        State::Vacant { .. }
        | State::OfferingCreate { .. }
        | State::AwaitingCreate(_)
        | State::HeldCreate(_)
        | State::ConfiguringCreate(_)
        | State::ConfiguredCreate(_)
        | State::OfferingRestore { .. }
        | State::AwaitingRestore(_)
        | State::PublishingReplay(_)
        | State::HeldRestore(_)
        | State::PreparedRestore(_)
        | State::StartingReader(_)
        | State::ClosingRestore { .. }
        | State::RouteLost { .. }
        | State::StoppedAwaitingReply(_) => None,
    };
    let Some(run) = run.cloned() else {
        return Err((state, Command::ReaderStopped(reason)));
    };
    let receipt = lost_receipt(&state, taken);
    store(
        State::RouteLost { run, receipt },
        Effect::ReaderEnded {
            release: Release::new(instance, state, true),
            report_loss,
        },
    )
}

#[cfg(test)]
#[path = "opening_step_test.rs"]
mod tests;

fn withdraw_setters<A: OpeningAdapter>(
    setters: Vec<PendingSetter<A>>,
    effect: Effect<A>,
) -> Effect<A> {
    if setters.is_empty() {
        effect
    } else {
        Effect::WithdrawSetters(setters, Box::new(effect))
    }
}

#[cfg(test)]
#[path = "opening_effect_order_test.rs"]
mod effect_order_tests;
#[cfg(test)]
#[path = "opening_matrix_test.rs"]
mod matrix_tests;
