use super::{
    EntrySlot, NotSentReason, QueueLineEffect, QueueLineEvent, QueueLineMachine, QueuedEntry,
    QueuedEntryEvent, SessionCell, SessionCellEffect, SessionCellEvent, SessionCellRefusal,
    SessionLifecycleEvent, SessionSetting, SessionSettingEvent, SessionSettingMachine,
    SessionSettingRefusal, SessionTurn, SessionTurnEvent, SessionTurnMachine, SessionTurnRefusal,
    SettingValueId, StateMachine, StateMachineResult, Transition, TransitionError, UnresolvedCause,
    end_line, entry_move, lifecycle_move, lift, turn_ended, withdraw_all,
};

pub struct SessionCellMachine;

impl StateMachine for SessionCellMachine {
    type State = SessionCell;
    type Event = SessionCellEvent;
    type Effect = SessionCellEffect;
    type Error = SessionCellRefusal;

    fn transition(cell: &SessionCell, event: SessionCellEvent) -> StateMachineResult<Self> {
        use SessionCellEvent as V;
        match event {
            V::CreateAdmitted => lifecycle_move(cell, SessionLifecycleEvent::CreateAdmitted),
            V::LoadRequested { via, attempt } => {
                lifecycle_move(cell, SessionLifecycleEvent::LoadRequested { via, attempt })
            }
            V::Loaded { attempt } => {
                lifecycle_move(cell, SessionLifecycleEvent::Loaded { attempt })
            }
            V::LoadFailed { attempt } | V::LoadUnanswered { attempt } => {
                // The failed load's run ends, and with it every message that
                // waited in its line.
                let (mut next, mut effects) =
                    lifecycle_move(cell, SessionLifecycleEvent::LoadFailed { attempt })?;
                if matches!(event, V::LoadUnanswered { .. }) {
                    next.last_unanswered_restore = Some(attempt);
                }
                end_line(&mut next, NotSentReason::LoadFailed, &mut effects);
                Ok((next, effects))
            }
            V::CloseRequested { attempt } => {
                let turn_running = matches!(
                    cell.turn,
                    SessionTurn::Running { .. } | SessionTurn::Cancelling { .. }
                );
                lifecycle_move(
                    cell,
                    SessionLifecycleEvent::CloseRequested {
                        attempt,
                        turn_running,
                    },
                )
            }
            V::CloseDone { attempt } => {
                lifecycle_move(cell, SessionLifecycleEvent::CloseDone { attempt })
            }
            V::CloseFailed { attempt } => {
                lifecycle_move(cell, SessionLifecycleEvent::CloseFailed { attempt })
            }
            V::ActorExited { generation } => {
                lifecycle_move(cell, SessionLifecycleEvent::ActorExited { generation })
            }
            #[cfg(test)]
            V::Publish { generation } => {
                lifecycle_move(cell, SessionLifecycleEvent::Publish { generation })
            }
            V::Enqueue { operation } => {
                let Some(generation) = cell.run_generation() else {
                    // NotLoaded or Closing: answer with the lifecycle's own refusal.
                    return Err(
                        match lifecycle_move(cell, SessionLifecycleEvent::PromptRequested) {
                            Err(refusal) => refusal,
                            Ok(_) => TransitionError::Stale,
                        },
                    );
                };
                let (line, line_effects) = QueueLineMachine::transition(
                    &cell.line,
                    QueueLineEvent::Enqueue { epoch: generation },
                )
                .map_err(|refusal| lift(refusal, SessionCellRefusal::Line))?;
                let mut next = cell.clone();
                next.line = line;
                let mut effects = Vec::new();
                for effect in line_effects {
                    match effect {
                        QueueLineEffect::Admit { sequence } => {
                            effects.push(SessionCellEffect::Queued {
                                generation,
                                sequence,
                            });
                            next.entries.insert(
                                sequence,
                                EntrySlot {
                                    operation: operation.clone(),
                                    entry: QueuedEntry::Waiting,
                                    turn: None,
                                },
                            );
                        }
                        QueueLineEffect::WithdrawAll { reason } => {
                            withdraw_all(&mut next, reason, &mut effects)
                        }
                    }
                }
                Ok((next, effects))
            }
            V::Claim { sequence } => {
                if cell.head() != Some(sequence) {
                    return Err(TransitionError::Domain(SessionCellRefusal::NotHead));
                }
                entry_move(cell, sequence, QueuedEntryEvent::Claimed, None)
            }
            V::Commit { sequence } => {
                let Some(generation) = cell.live_generation() else {
                    return Err(TransitionError::Domain(SessionCellRefusal::NotLive));
                };
                if !cell.line_open_for(generation) {
                    return Err(TransitionError::Domain(SessionCellRefusal::NotLive));
                }
                if cell.head() != Some(sequence)
                    || cell.in_flight()
                    || cell.turn != SessionTurn::Idle
                {
                    return Err(TransitionError::Domain(SessionCellRefusal::NotHead));
                }
                entry_move(cell, sequence, QueuedEntryEvent::Commit, None)
            }
            V::StartSendClaimed { sequence } => {
                entry_move(cell, sequence, QueuedEntryEvent::StartSendClaimed, None)
            }
            V::MarkCommitted {
                sequence,
                transport_open,
                turn,
            } => {
                let run_live = cell
                    .live_generation()
                    .is_some_and(|generation| cell.line_open_for(generation));
                entry_move(
                    cell,
                    sequence,
                    QueuedEntryEvent::MarkCommitted {
                        transport_open,
                        run_live,
                    },
                    Some(turn),
                )
            }
            V::MarkFailed { sequence } => {
                entry_move(cell, sequence, QueuedEntryEvent::MarkFailed, None)
            }
            V::MarkBusy { sequence } => {
                entry_move(cell, sequence, QueuedEntryEvent::MarkBusy, None)
            }
            V::MarkUncertain { sequence } => {
                entry_move(cell, sequence, QueuedEntryEvent::MarkUncertain, None)
            }
            V::Withheld { sequence, turn } => {
                // Nobody is told of a turn that did not happen.
                let (idle, _the_turn_ended) = SessionTurnMachine::transition(
                    &cell.turn,
                    SessionTurnEvent::TurnEnded { turn },
                )
                .map_err(|refusal| lift(refusal, SessionCellRefusal::Turn))?;
                let (mut next, effects) =
                    entry_move(cell, sequence, QueuedEntryEvent::Withheld, None)?;
                next.turn = idle;
                if let Some(slot) = next.entries.get_mut(&sequence) {
                    slot.turn = None;
                }
                Ok((next, effects))
            }
            V::UnmarkCommitted { sequence } => {
                entry_move(cell, sequence, QueuedEntryEvent::UnmarkCommitted, None)
            }
            V::UnmarkFailed { sequence } => {
                entry_move(cell, sequence, QueuedEntryEvent::UnmarkFailed, None)
            }
            V::CancelEntry { operation } => {
                let sequence = cell
                    .entries
                    .iter()
                    .find(|(_, slot)| slot.operation == operation)
                    .map(|(sequence, _)| *sequence)
                    .ok_or(TransitionError::Domain(SessionCellRefusal::UnknownEntry))?;
                entry_move(cell, sequence, QueuedEntryEvent::Cancel, None)
            }
            V::PromptStarted { turn } => {
                if cell.live_generation().is_none() {
                    // NotLoaded, Loading or Closing: the lifecycle's refusal.
                    return Err(
                        match lifecycle_move(cell, SessionLifecycleEvent::PromptRequested) {
                            Err(refusal) => refusal,
                            Ok(_) => TransitionError::Stale,
                        },
                    );
                }
                if cell.in_flight() {
                    return Err(TransitionError::Domain(SessionCellRefusal::Turn(
                        SessionTurnRefusal::TurnRunning,
                    )));
                }
                let (opened, effects) = SessionTurnMachine::transition(
                    &cell.turn,
                    SessionTurnEvent::PromptStarted { turn },
                )
                .map_err(|refusal| lift(refusal, SessionCellRefusal::Turn))?;
                let mut next = cell.clone();
                next.turn = opened;
                Ok((
                    next,
                    effects.into_iter().map(SessionCellEffect::Turn).collect(),
                ))
            }
            V::SteerRequested { agent_steers } => {
                let (turn, effects) = SessionTurnMachine::transition(
                    &cell.turn,
                    SessionTurnEvent::SteerRequested { agent_steers },
                )
                .map_err(|refusal| lift(refusal, SessionCellRefusal::Turn))?;
                let mut next = cell.clone();
                next.turn = turn;
                Ok((
                    next,
                    effects.into_iter().map(SessionCellEffect::Turn).collect(),
                ))
            }
            V::CancelTurn => {
                let (turn, effects) =
                    SessionTurnMachine::transition(&cell.turn, SessionTurnEvent::CancelRequested)
                        .map_err(|refusal| lift(refusal, SessionCellRefusal::Turn))?;
                let mut next = cell.clone();
                next.turn = turn;
                Ok((
                    next,
                    effects.into_iter().map(SessionCellEffect::Turn).collect(),
                ))
            }
            V::TurnEnded { turn, outcome } => turn_ended(cell, turn, outcome),
            #[cfg(test)]
            V::Stop => {
                let mut next = cell.clone();
                let mut effects = Vec::new();
                end_line(&mut next, NotSentReason::RouterShuttingDown, &mut effects);
                Ok((next, effects))
            }
            #[cfg(test)]
            V::ConnectionClosed => {
                let mut next = cell.clone();
                let mut effects = Vec::new();
                end_line(
                    &mut next,
                    NotSentReason::ProviderConnectionClosed,
                    &mut effects,
                );
                Ok((next, effects))
            }
            V::Setting {
                kind,
                event,
                initial,
            } => {
                let current =
                    cell.settings
                        .get(&kind)
                        .cloned()
                        .unwrap_or(SessionSetting::Current {
                            value: initial.unwrap_or_else(|| SettingValueId(String::new())),
                        });
                let (setting, _effects) = SessionSettingMachine::transition(&current, event)
                    .map_err(|refusal| lift(refusal, SessionCellRefusal::Setting))?;
                let mut next = cell.clone();
                next.settings.insert(kind, setting);
                Ok((next, Vec::new()))
            }
            V::AcceptSettings => {
                if cell.any_setting_outcome_unknown() {
                    return Err(TransitionError::Domain(SessionCellRefusal::Setting(
                        SessionSettingRefusal::OutcomeUnknown,
                    )));
                }
                let mut next = cell.clone();
                let mut effects = Vec::new();
                for (kind, setting) in &cell.settings {
                    if let SessionSetting::Unresolved {
                        cause: UnresolvedCause::DefiniteFailure,
                        ..
                    } = setting
                        && let Ok((accepted, _)) =
                            SessionSettingMachine::transition(setting, SessionSettingEvent::Accept)
                    {
                        next.settings.insert(*kind, accepted);
                        effects.push(SessionCellEffect::SettingAccepted { kind: *kind });
                    }
                }
                Ok((next, effects))
            }
            V::KeepFastOff(keep) => {
                let mut next = cell.clone();
                next.keep_fast_off = keep;
                Ok((next, Vec::new()))
            }
        }
    }

    /// The composite's moves are its sub-machines' declared moves, each
    /// checked by its own table test; the composite is proven by its
    /// property tests.
    fn transitions() -> &'static [Transition] {
        &[]
    }
}
