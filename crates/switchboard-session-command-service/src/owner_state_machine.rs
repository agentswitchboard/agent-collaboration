//! The command owner's stop fence and queue release obligations under the session lock.
#![deny(clippy::wildcard_enum_match_arm)]
use crate::command_ports::{AgentLiveState, TurnEnding};
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition,
};
use std::collections::BTreeMap;
use switchboard_session_log::QueuePauseReason;
use switchboard_session_payloads::TurnId;

/// Explicit releases accepted while a stop is settling. Each named release
/// keeps the command that caused it for the atomic pause and release.
#[derive(Clone, Default)]
pub(crate) enum AfterStop {
    #[default]
    Pause,
    Resume,
    Named(BTreeMap<String, String>),
}

impl AfterStop {
    /// A release saved before the stop's queue-wide pause must survive that pause.
    pub(crate) fn remember_release(&mut self, target: &str, request: &str) {
        if matches!(self, Self::Pause) {
            *self = Self::Named(BTreeMap::new());
        }
        if let Self::Named(releases) = self {
            releases.insert(target.to_owned(), request.to_owned());
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct OwnerGateState {
    /// Only a provider-record failure needs the directory commit wake.
    pub(crate) awaiting_record: bool,
    /// R68: the turn a stop was sent for; no next turn starts until it settles.
    pub(crate) stop_fence: Option<TurnId>,
    pub(crate) after_stop: AfterStop,
    /// The last turn whose end was settled. A missed end is settled early, and its event
    /// can still arrive: it must not pause what someone has resumed since.
    pub(crate) settled_turn: Option<TurnId>,
    /// Followers of this direct start do not inherit the previous turn's stop.
    pub(crate) started_after_stop: Option<TurnId>,
    /// A settled stop or unavailable authority parks the queue even if the log is down.
    pub(crate) pause_owed: Option<switchboard_session_log::QueuePauseReason>,
    /// A restart begins with a paused queue and no observation yet.
    pub(crate) closures_seen: Option<u64>,
    /// Last ready epoch observed while the sender could not be checked.
    pub(crate) authority_wait: Option<u64>,
}
impl StateTag for OwnerGateState {
    fn state_tag(&self) -> &'static str {
        if self.stop_fence.is_some() {
            "fenced"
        } else {
            "open"
        }
    }
    fn is_terminal(&self) -> bool {
        false
    }
}
#[derive(Clone)]
pub(crate) enum GateEvent {
    BeginStopFence(TurnId),
    RollbackStopFence(Option<TurnId>),
    ConfirmStopFence,
    ObserveTurnStarted(Option<TurnId>),
    SettleTurnEnd(TurnId, TurnEnding),
    AcceptRelease(Option<AgentLiveState>),
    CloseTurn(Option<AgentLiveState>),
    ObserveClosedCount(u64),
    RecordClosedCount(u64),
    OweClosurePause,
    SetAuthorityWait(Option<u64>),
    SetAwaitingRecord(bool),
    SetPause(Option<QueuePauseReason>),
    RememberRelease(String, String),
    ResetRelease,
    ResumeQueue,
}
impl EventTag for GateEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::BeginStopFence(..) => "BeginStopFence",
            Self::RollbackStopFence(..) => "RollbackStopFence",
            Self::ConfirmStopFence => "ConfirmStopFence",
            Self::ObserveTurnStarted(..) => "ObserveTurnStarted",
            Self::SettleTurnEnd(..) => "SettleTurnEnd",
            Self::AcceptRelease(..) => "AcceptRelease",
            Self::CloseTurn(..) => "CloseTurn",
            Self::ObserveClosedCount(..) => "ObserveClosedCount",
            Self::RecordClosedCount(..) => "RecordClosedCount",
            Self::OweClosurePause => "OweClosurePause",
            Self::SetAuthorityWait(..) => "SetAuthorityWait",
            Self::SetAwaitingRecord(..) => "SetAwaitingRecord",
            Self::SetPause(..) => "SetPause",
            Self::RememberRelease(..) => "RememberRelease",
            Self::ResetRelease => "ResetRelease",
            Self::ResumeQueue => "ResumeQueue",
        }
    }
}
pub(crate) struct OwnerGateMachine;
#[derive(Debug)]
pub(crate) enum GateRefusal {}
impl RefusalTag for GateRefusal {
    fn refusal_tag(&self) -> &'static str {
        match *self {}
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
    edge("open", "BeginStopFence", "fenced"),
    edge("fenced", "BeginStopFence", "fenced"),
    edge("open", "RollbackStopFence", "open"),
    edge("open", "RollbackStopFence", "fenced"),
    edge("fenced", "RollbackStopFence", "open"),
    edge("fenced", "RollbackStopFence", "fenced"),
    edge("open", "ConfirmStopFence", "open"),
    edge("fenced", "ConfirmStopFence", "fenced"),
    edge("open", "ObserveTurnStarted", "open"),
    edge("fenced", "ObserveTurnStarted", "fenced"),
    edge("open", "SettleTurnEnd", "open"),
    edge("fenced", "SettleTurnEnd", "open"),
    edge("fenced", "SettleTurnEnd", "fenced"),
    edge("open", "AcceptRelease", "open"),
    edge("open", "AcceptRelease", "fenced"),
    edge("fenced", "AcceptRelease", "open"),
    edge("fenced", "AcceptRelease", "fenced"),
    edge("open", "CloseTurn", "open"),
    edge("fenced", "CloseTurn", "open"),
    edge("open", "ObserveClosedCount", "open"),
    edge("fenced", "ObserveClosedCount", "fenced"),
    edge("open", "RecordClosedCount", "open"),
    edge("fenced", "RecordClosedCount", "fenced"),
    edge("open", "OweClosurePause", "open"),
    edge("fenced", "OweClosurePause", "fenced"),
    edge("open", "SetAuthorityWait", "open"),
    edge("fenced", "SetAuthorityWait", "fenced"),
    edge("open", "SetAwaitingRecord", "open"),
    edge("fenced", "SetAwaitingRecord", "fenced"),
    edge("open", "SetPause", "open"),
    edge("fenced", "SetPause", "fenced"),
    edge("open", "RememberRelease", "open"),
    edge("fenced", "RememberRelease", "fenced"),
    edge("open", "ResetRelease", "open"),
    edge("fenced", "ResetRelease", "fenced"),
    edge("open", "ResumeQueue", "open"),
    edge("fenced", "ResumeQueue", "fenced"),
];
impl StateMachine for OwnerGateMachine {
    type State = OwnerGateState;
    type Event = GateEvent;
    type Effect = ();
    type Error = GateRefusal;
    fn transitions() -> &'static [Transition] {
        TRANSITIONS
    }
    fn transition(state: &OwnerGateState, event: GateEvent) -> StateMachineResult<Self> {
        Ok((Self::next_state(state, event), Vec::new()))
    }
}

impl OwnerGateMachine {
    pub(crate) fn next_state(state: &OwnerGateState, event: GateEvent) -> OwnerGateState {
        let mut next = state.clone();
        match event {
            GateEvent::BeginStopFence(turn) => next.stop_fence = Some(turn),
            GateEvent::RollbackStopFence(prior) => next.stop_fence = prior,
            GateEvent::ConfirmStopFence => {
                next.authority_wait = None;
                next.after_stop = AfterStop::Pause;
            }
            GateEvent::ObserveTurnStarted(turn) => next.started_after_stop = turn,
            GateEvent::SettleTurnEnd(turn, ending) => next.settle_end(&turn, ending),
            GateEvent::AcceptRelease(live) => next.accept_release(live.as_ref()),
            GateEvent::CloseTurn(live) => next.settle_closed_turn(live),
            GateEvent::ObserveClosedCount(count) => next.observe_closed_count(count),
            GateEvent::RecordClosedCount(count) => next.closures_seen = Some(count),
            GateEvent::OweClosurePause => next.owe_closure_pause(),
            GateEvent::SetAuthorityWait(epoch) => next.authority_wait = epoch,
            GateEvent::SetAwaitingRecord(waiting) => next.awaiting_record = waiting,
            GateEvent::SetPause(reason) => next.pause_owed = reason,
            GateEvent::RememberRelease(target, request) => {
                next.after_stop.remember_release(&target, &request)
            }
            GateEvent::ResetRelease => next.after_stop = AfterStop::Pause,
            GateEvent::ResumeQueue => {
                next.after_stop = if next.stop_fence.is_some() {
                    AfterStop::Resume
                } else {
                    AfterStop::Pause
                }
            }
        }
        next
    }
}
impl OwnerGateState {
    /// The person's saved release wins over the last end already visible at
    /// that point. A turn still stopping keeps its existing settlement rules.
    fn accept_release(&mut self, live: Option<&AgentLiveState>) {
        self.authority_wait = None;
        self.pause_owed = None;
        let Some(live) = live else { return };
        if live.running_turn().is_none() {
            if let Some((turn, _)) = &live.last_ended {
                self.settled_turn = Some(turn.clone());
                if self.stop_fence.as_ref() == Some(turn) {
                    self.stop_fence = None;
                }
            }
        } else if self.stop_fence.is_none() {
            self.stop_fence = live.stopping_turn().cloned();
        }
    }

    /// Both a hub event and a snapshot can settle a stop. Only the first
    /// observation may park the queue or consume a remembered release.
    fn settle_end(&mut self, turn: &TurnId, ending: TurnEnding) {
        if self.settled_turn.as_ref() == Some(turn) {
            return;
        }
        self.started_after_stop = None;
        self.settled_turn = Some(turn.clone());
        if self.stop_fence.as_ref() == Some(turn) {
            self.stop_fence = None;
            if matches!(self.after_stop, AfterStop::Resume) {
                self.after_stop = AfterStop::Pause;
                return;
            }
        } else if ending != TurnEnding::Cancelled {
            return;
        }
        self.authority_wait = None;
        self.pause_owed = Some(switchboard_session_log::QueuePauseReason::UserInterrupt);
    }
}
impl OwnerGateState {
    /// The first observation after restart inherits the restart pause. Thereafter
    /// even a close and reopen between two reads must cancel automatic releases.
    fn observe_closed_count(&mut self, count: u64) {
        if self
            .closures_seen
            .replace(count)
            .is_some_and(|seen| count > seen)
        {
            self.owe_closure_pause();
        }
    }

    fn owe_closure_pause(&mut self) {
        self.authority_wait = None;
        self.after_stop = AfterStop::Pause;
        self.started_after_stop = None;
        self.pause_owed = Some(QueuePauseReason::SessionClosed);
    }
}
impl OwnerGateState {
    /// A confirmed close or End has already parked this turn's queue.
    /// Its later turn-end notification must not pause a new release.
    fn settle_closed_turn(&mut self, live: Option<AgentLiveState>) {
        let stopped = self.stop_fence.take();
        let closing_turn = live
            .as_ref()
            .and_then(|snapshot| snapshot.running_turn().cloned())
            .or(stopped)
            .or_else(|| live.and_then(|snapshot| snapshot.last_ended.map(|(turn, _)| turn)));
        if let Some(turn) = closing_turn {
            self.settled_turn = Some(turn);
        }
        self.after_stop = AfterStop::Pause;
        self.pause_owed = None;
    }
}
#[cfg(test)]
#[path = "owner_state_machine_test.rs"]
mod tests;
