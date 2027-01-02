//! Admission, the one active refresh flight, and the one Keychain call it may have running.
//!
//! A Keychain call runs on an operating system thread that nothing can stop. When a flight
//! gives up on one, the call is recorded as late. It stays recorded after the flight ends,
//! so the next flight waits for it and a drain does not report idle while it runs.
#![deny(clippy::wildcard_enum_match_arm)]

use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum RefreshCoordinatorState {
    Idle {
        late_blocking_op: Option<u64>,
    },
    /// The flight has not written to the Keychain.
    Refreshing {
        flight_id: u64,
        blocking_op: Option<u64>,
        late_blocking_op: Option<u64>,
    },
    /// The flight has written to the Keychain at least once, or is writing now. A write that
    /// was refused because the item changed is followed by a load of the newer item, which
    /// `save_op_id` then names.
    Saving {
        flight_id: u64,
        save_op_id: Option<u64>,
        late_blocking_op: Option<u64>,
    },
    /// Admission is closed for good. The admitted flight still runs to its end.
    Draining {
        active_flight: Option<u64>,
        blocking_op: Option<u64>,
        late_blocking_op: Option<u64>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RefreshCoordinatorEvent {
    /// `flight_id` names the new flight; joining an active flight leaves it unused.
    AdmitOrJoinFlight {
        flight_id: u64,
    },
    EnterBlockingLoad {
        op_id: u64,
    },
    EnterSaving {
        save_op_id: u64,
    },
    BlockingOpFinished {
        op_id: u64,
    },
    BlockingOpTimedOut {
        op_id: u64,
    },
    FlightSettled {
        flight_id: u64,
    },
    BeginDrain,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RefreshCoordinatorEffect {
    SpawnDetachedFlight {
        flight_id: u64,
        wait_late_op: Option<u64>,
    },
    JoinActiveFlight {
        flight_id: u64,
    },
    LogLateSettlement {
        op_id: u64,
    },
    WakeLateWaiters,
    NotifyIdle,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RefreshCoordinatorRefusal {
    AdmissionClosed,
}

impl StateTag for RefreshCoordinatorState {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Idle { .. } => "idle",
            Self::Refreshing { .. } => "refreshing",
            Self::Saving { .. } => "saving",
            Self::Draining { .. } => "draining",
        }
    }

    fn is_terminal(&self) -> bool {
        false
    }
}

impl EventTag for RefreshCoordinatorEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::AdmitOrJoinFlight { .. } => "admitOrJoinFlight",
            Self::EnterBlockingLoad { .. } => "enterBlockingLoad",
            Self::EnterSaving { .. } => "enterSaving",
            Self::BlockingOpFinished { .. } => "blockingOpFinished",
            Self::BlockingOpTimedOut { .. } => "blockingOpTimedOut",
            Self::FlightSettled { .. } => "flightSettled",
            Self::BeginDrain => "beginDrain",
        }
    }
}

impl RefusalTag for RefreshCoordinatorRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::AdmissionClosed => "admissionClosed",
        }
    }
}

const fn edge(from: &'static str, event: &'static str, to: &'static str) -> Transition {
    Transition {
        from,
        event,
        to,
        terminal: false,
    }
}

const TRANSITIONS: &[Transition] = &[
    edge("idle", "admitOrJoinFlight", "refreshing"),
    edge("idle", "blockingOpFinished", "idle"),
    edge("idle", "beginDrain", "draining"),
    edge("refreshing", "admitOrJoinFlight", "refreshing"),
    edge("refreshing", "enterBlockingLoad", "refreshing"),
    edge("refreshing", "enterSaving", "saving"),
    edge("refreshing", "blockingOpFinished", "refreshing"),
    edge("refreshing", "blockingOpTimedOut", "refreshing"),
    edge("refreshing", "flightSettled", "idle"),
    edge("refreshing", "beginDrain", "draining"),
    edge("saving", "admitOrJoinFlight", "saving"),
    edge("saving", "enterBlockingLoad", "saving"),
    edge("saving", "enterSaving", "saving"),
    edge("saving", "blockingOpFinished", "saving"),
    edge("saving", "blockingOpTimedOut", "saving"),
    edge("saving", "flightSettled", "idle"),
    edge("saving", "beginDrain", "draining"),
    edge("draining", "enterBlockingLoad", "draining"),
    edge("draining", "enterSaving", "draining"),
    edge("draining", "blockingOpFinished", "draining"),
    edge("draining", "blockingOpTimedOut", "draining"),
    edge("draining", "flightSettled", "draining"),
    edge("draining", "beginDrain", "draining"),
];

/// The Keychain calls of one state: the running one, and the one a flight gave up on.
#[derive(Clone, Copy)]
struct KeychainCalls {
    running: Option<u64>,
    late: Option<u64>,
}

impl KeychainCalls {
    const fn late_only(late: Option<u64>) -> Self {
        Self {
            running: None,
            late,
        }
    }

    /// At most one call exists at a time, and an unfinished late call counts.
    const fn started(self, op_id: u64) -> Option<Self> {
        match self {
            Self {
                running: None,
                late: None,
            } => Some(Self {
                running: Some(op_id),
                late: None,
            }),
            Self { .. } => None,
        }
    }

    fn finished(self, op_id: u64) -> Option<(Self, Vec<RefreshCoordinatorEffect>)> {
        if self.running == Some(op_id) {
            return Some((Self::late_only(self.late), vec![]));
        }
        (self.late == Some(op_id)).then(|| {
            (
                Self { late: None, ..self },
                vec![
                    RefreshCoordinatorEffect::LogLateSettlement { op_id },
                    RefreshCoordinatorEffect::WakeLateWaiters,
                ],
            )
        })
    }

    /// `None` when the call already finished: its result stands.
    fn timed_out(self, op_id: u64) -> Option<Self> {
        (self.running == Some(op_id)).then(|| Self::late_only(Some(op_id)))
    }

    /// A flight that ends with its call still running leaves that call late.
    fn abandoned(self) -> Self {
        Self::late_only(self.late.or(self.running))
    }
}

fn draining(
    active_flight: Option<u64>,
    calls: KeychainCalls,
    mut effects: Vec<RefreshCoordinatorEffect>,
) -> (RefreshCoordinatorState, Vec<RefreshCoordinatorEffect>) {
    if active_flight.is_none() && calls.running.is_none() && calls.late.is_none() {
        effects.push(RefreshCoordinatorEffect::NotifyIdle);
    }
    (
        RefreshCoordinatorState::Draining {
            active_flight,
            blocking_op: calls.running,
            late_blocking_op: calls.late,
        },
        effects,
    )
}

pub(super) struct RefreshCoordinatorMachine;

impl StateMachine for RefreshCoordinatorMachine {
    type State = RefreshCoordinatorState;
    type Event = RefreshCoordinatorEvent;
    type Effect = RefreshCoordinatorEffect;
    type Error = RefreshCoordinatorRefusal;

    fn transitions() -> &'static [Transition] {
        TRANSITIONS
    }

    fn transition(state: &Self::State, event: Self::Event) -> StateMachineResult<Self> {
        use RefreshCoordinatorEffect as Effect;
        use RefreshCoordinatorEvent as Event;
        use RefreshCoordinatorState as State;
        let not_allowed = TransitionError::NotAllowed {
            state: state.state_tag(),
            event: event.event_tag(),
        };
        match state {
            State::Idle { late_blocking_op } => {
                let calls = KeychainCalls::late_only(*late_blocking_op);
                match event {
                    Event::AdmitOrJoinFlight { flight_id } => Ok((
                        State::Refreshing {
                            flight_id,
                            blocking_op: None,
                            late_blocking_op: calls.late,
                        },
                        vec![Effect::SpawnDetachedFlight {
                            flight_id,
                            wait_late_op: calls.late,
                        }],
                    )),
                    Event::BlockingOpFinished { op_id } => {
                        let (calls, effects) =
                            calls.finished(op_id).ok_or(TransitionError::Stale)?;
                        Ok((
                            State::Idle {
                                late_blocking_op: calls.late,
                            },
                            effects,
                        ))
                    }
                    Event::BeginDrain => Ok(draining(None, calls, vec![])),
                    Event::BlockingOpTimedOut { .. } | Event::FlightSettled { .. } => {
                        Err(TransitionError::Stale)
                    }
                    Event::EnterBlockingLoad { .. } | Event::EnterSaving { .. } => Err(not_allowed),
                }
            }
            State::Refreshing {
                flight_id,
                blocking_op,
                late_blocking_op,
            } => {
                let calls = KeychainCalls {
                    running: *blocking_op,
                    late: *late_blocking_op,
                };
                let refreshing = |calls: KeychainCalls| State::Refreshing {
                    flight_id: *flight_id,
                    blocking_op: calls.running,
                    late_blocking_op: calls.late,
                };
                match event {
                    Event::AdmitOrJoinFlight { .. } => Ok((
                        state.clone(),
                        vec![Effect::JoinActiveFlight {
                            flight_id: *flight_id,
                        }],
                    )),
                    Event::EnterBlockingLoad { op_id } => {
                        let calls = calls.started(op_id).ok_or(not_allowed)?;
                        Ok((refreshing(calls), vec![]))
                    }
                    Event::EnterSaving { save_op_id } => {
                        let calls = calls.started(save_op_id).ok_or(not_allowed)?;
                        Ok((
                            State::Saving {
                                flight_id: *flight_id,
                                save_op_id: calls.running,
                                late_blocking_op: calls.late,
                            },
                            vec![],
                        ))
                    }
                    Event::BlockingOpFinished { op_id } => {
                        let (calls, effects) =
                            calls.finished(op_id).ok_or(TransitionError::Stale)?;
                        Ok((refreshing(calls), effects))
                    }
                    Event::BlockingOpTimedOut { op_id } => {
                        let calls = calls.timed_out(op_id).ok_or(TransitionError::Stale)?;
                        Ok((refreshing(calls), vec![]))
                    }
                    Event::FlightSettled { flight_id: settled } => {
                        if settled != *flight_id {
                            return Err(TransitionError::Stale);
                        }
                        Ok((
                            State::Idle {
                                late_blocking_op: calls.abandoned().late,
                            },
                            vec![],
                        ))
                    }
                    Event::BeginDrain => Ok(draining(Some(*flight_id), calls, vec![])),
                }
            }
            State::Saving {
                flight_id,
                save_op_id,
                late_blocking_op,
            } => {
                let calls = KeychainCalls {
                    running: *save_op_id,
                    late: *late_blocking_op,
                };
                let saving = |calls: KeychainCalls| State::Saving {
                    flight_id: *flight_id,
                    save_op_id: calls.running,
                    late_blocking_op: calls.late,
                };
                match event {
                    Event::AdmitOrJoinFlight { .. } => Ok((
                        state.clone(),
                        vec![Effect::JoinActiveFlight {
                            flight_id: *flight_id,
                        }],
                    )),
                    Event::EnterBlockingLoad { op_id }
                    | Event::EnterSaving { save_op_id: op_id } => {
                        let calls = calls.started(op_id).ok_or(not_allowed)?;
                        Ok((saving(calls), vec![]))
                    }
                    Event::BlockingOpFinished { op_id } => {
                        let (calls, effects) =
                            calls.finished(op_id).ok_or(TransitionError::Stale)?;
                        Ok((saving(calls), effects))
                    }
                    Event::BlockingOpTimedOut { op_id } => {
                        let calls = calls.timed_out(op_id).ok_or(TransitionError::Stale)?;
                        Ok((saving(calls), vec![]))
                    }
                    Event::FlightSettled { flight_id: settled } => {
                        if settled != *flight_id {
                            return Err(TransitionError::Stale);
                        }
                        Ok((
                            State::Idle {
                                late_blocking_op: calls.abandoned().late,
                            },
                            vec![],
                        ))
                    }
                    Event::BeginDrain => Ok(draining(Some(*flight_id), calls, vec![])),
                }
            }
            State::Draining {
                active_flight,
                blocking_op,
                late_blocking_op,
            } => {
                let calls = KeychainCalls {
                    running: *blocking_op,
                    late: *late_blocking_op,
                };
                match event {
                    Event::AdmitOrJoinFlight { .. } => Err(TransitionError::Domain(
                        RefreshCoordinatorRefusal::AdmissionClosed,
                    )),
                    Event::EnterBlockingLoad { op_id }
                    | Event::EnterSaving { save_op_id: op_id } => {
                        if active_flight.is_none() {
                            return Err(not_allowed);
                        }
                        let calls = calls.started(op_id).ok_or(not_allowed)?;
                        Ok(draining(*active_flight, calls, vec![]))
                    }
                    Event::BlockingOpFinished { op_id } => {
                        let (calls, effects) =
                            calls.finished(op_id).ok_or(TransitionError::Stale)?;
                        Ok(draining(*active_flight, calls, effects))
                    }
                    Event::BlockingOpTimedOut { op_id } => {
                        let calls = calls.timed_out(op_id).ok_or(TransitionError::Stale)?;
                        Ok(draining(*active_flight, calls, vec![]))
                    }
                    Event::FlightSettled { flight_id } => {
                        if *active_flight != Some(flight_id) {
                            return Err(TransitionError::Stale);
                        }
                        Ok(draining(None, calls.abandoned(), vec![]))
                    }
                    Event::BeginDrain => Ok(draining(*active_flight, calls, vec![])),
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "coordinator_machine_test.rs"]
mod tests;
