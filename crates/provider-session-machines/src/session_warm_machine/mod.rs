//! Idle deadlines, policy refreshes and ping budgets for one session.
#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
use crate::{
    MonotonicInstant,
    cache_warm_policy::{SCHEDULE_MISSED_WARM_GRACE, WarmInstant, missed_fire_grace},
};
use session_event_model::InputId;
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use std::time::Duration;
pub use switchboard_harness_contracts::TurnTokenUsage;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WarmCadence {
    pub every: Duration,
    pub max_pings: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicySlot {
    Fixed(WarmCadence),
    Unresolved { fallback: Option<WarmCadence> },
    Stale,
    Disabled,
    Enabled(WarmCadence),
}
impl PolicySlot {
    pub fn cadence(self) -> Option<WarmCadence> {
        match self {
            Self::Fixed(c) | Self::Enabled(c) => Some(c),
            Self::Unresolved { fallback } => fallback,
            Self::Disabled | Self::Stale => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColdReason {
    NeverRan,
    PolicyDisabled,
    PolicyStale,
    PingBudgetExhausted { pings_sent: u32 },
    CacheMissed,
    LatePingDropped,
    WarmRefused,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdleAnchor {
    pub last_real_end: WarmInstant,
    pub last_turn_end: WarmInstant,
    pub pings_sent: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WarmPingOutcome {
    Hit,
    Miss,
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WarmPingRecord {
    pub quiet_duration: Duration,
    pub ping_index: u32,
    pub cached_tokens: Option<u64>,
    pub new_tokens: Option<u64>,
    pub outcome: WarmPingOutcome,
}

impl WarmPingRecord {
    fn completed(quiet_duration: Duration, ping_index: u32, usage: Option<TurnTokenUsage>) -> Self {
        let usage = usage.unwrap_or_default();
        let cached_tokens = usage.cached_read_tokens;
        let new_tokens = match (usage.input_tokens, usage.cache_write_tokens) {
            (None, None) => None,
            (input, write) => Some(
                input
                    .unwrap_or_default()
                    .saturating_add(write.unwrap_or_default()),
            ),
        };
        // Compare the two halves directly to avoid overflowing twice the read count.
        let outcome = match (
            cached_tokens.unwrap_or_default(),
            new_tokens.unwrap_or_default(),
        ) {
            (0, 0) => WarmPingOutcome::Unknown,
            (cached, new) if cached >= new => WarmPingOutcome::Hit,
            _ => WarmPingOutcome::Miss,
        };
        Self {
            quiet_duration,
            ping_index,
            cached_tokens,
            new_tokens,
            outcome,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActiveTurn {
    Real,
    Warm {
        input: InputId,
        quiet_duration: Duration,
        prior: IdleAnchor,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionWarmState {
    Cold {
        reason: ColdReason,
        anchor: Option<IdleAnchor>,
    },
    ResolvingPolicy {
        refresh_queued: bool,
        anchor: IdleAnchor,
    },
    Armed {
        deadline: MonotonicInstant,
        anchor: IdleAnchor,
    },
    SubmittingWarm {
        input: InputId,
        quiet_duration: Duration,
        anchor: IdleAnchor,
    },
    Busy {
        turn: ActiveTurn,
    },
}

/// Epoch survives phase changes so a callback cannot match a later timer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionWarm {
    pub phase: SessionWarmState,
    pub policy: PolicySlot,
    pub epoch: u64,
    pending: Vec<(InputId, Duration, IdleAnchor)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionWarmEvent {
    HistoryRestored {
        anchor: IdleAnchor,
        stopped: Option<ColdReason>,
        now: WarmInstant,
    },
    TurnStarted {
        input: Option<InputId>,
    },
    InputJoined {
        input: InputId,
    },
    TurnEnded {
        at: WarmInstant,
        now: WarmInstant,
        usage: Option<TurnTokenUsage>,
    },
    PolicyInvalidated,
    PolicyResolved {
        epoch: u64,
        resolved: Option<Option<WarmCadence>>,
        now: WarmInstant,
    },
    TimerFired {
        epoch: u64,
        input: InputId,
        now: WarmInstant,
    },
    WarmRefused {
        input: InputId,
    },
    SessionGone,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionWarmEffect {
    Disarm,
    ResolvePolicy {
        epoch: u64,
    },
    ArmTimer {
        epoch: u64,
        deadline: MonotonicInstant,
    },
    SubmitWarm {
        input: InputId,
        previous_pings: u32,
    },
    PersistWarmState {
        anchor: IdleAnchor,
        input: Option<InputId>,
        stopped: Option<ColdReason>,
    },
    RecordWarmPingMetric(WarmPingRecord),
}

use ColdReason as Reason;
use SessionWarmEffect as Effect;
use SessionWarmEvent as Event;
use SessionWarmState as Phase;

impl SessionWarm {
    pub fn new(policy: PolicySlot) -> Self {
        Self {
            phase: Phase::Cold {
                reason: Reason::NeverRan,
                anchor: None,
            },
            policy,
            epoch: 0,
            pending: Vec::new(),
        }
    }

    pub fn apply(&mut self, event: Event) -> Vec<Effect> {
        let Ok((next, effects)) = SessionWarmMachine::transition(self, event) else {
            return Vec::new();
        };
        *self = next;
        effects
    }

    fn advance(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }
    fn resolve(&mut self, anchor: IdleAnchor, effects: &mut Vec<Effect>) {
        self.advance();
        self.phase = Phase::ResolvingPolicy {
            refresh_queued: false,
            anchor,
        };
        effects.push(Effect::ResolvePolicy { epoch: self.epoch });
    }
    fn stop(&mut self, anchor: IdleAnchor, reason: Reason, effects: &mut Vec<Effect>) {
        self.phase = Phase::Cold {
            reason,
            anchor: Some(anchor),
        };
        effects.push(Effect::Disarm);
    }
    fn budget_exhausted(&self, anchor: IdleAnchor, cadence: WarmCadence) -> bool {
        let in_flight = u32::try_from(self.pending.len()).unwrap_or(u32::MAX);
        anchor.pings_sent.saturating_add(in_flight) >= cadence.max_pings
    }

    fn schedule(&mut self, anchor: IdleAnchor, now: WarmInstant, effects: &mut Vec<Effect>) {
        let Some(cadence) = self.policy.cadence() else {
            let reason = if self.policy == PolicySlot::Stale {
                Reason::PolicyStale
            } else {
                Reason::PolicyDisabled
            };
            return self.stop(anchor, reason, effects);
        };
        let elapsed = now.elapsed_since(anchor.last_turn_end);
        if self.budget_exhausted(anchor, cadence) {
            self.stop(
                anchor,
                Reason::PingBudgetExhausted {
                    pings_sent: anchor.pings_sent,
                },
                effects,
            );
        } else if elapsed > cadence.every.saturating_add(SCHEDULE_MISSED_WARM_GRACE) {
            self.stop(anchor, Reason::LatePingDropped, effects);
        } else {
            self.advance();
            let deadline = now.mono.after(cadence.every.saturating_sub(elapsed));
            self.phase = Phase::Armed { deadline, anchor };
            effects.push(Effect::ArmTimer {
                epoch: self.epoch,
                deadline,
            });
        }
    }

    fn idle(&mut self, anchor: IdleAnchor, now: WarmInstant, effects: &mut Vec<Effect>) {
        if matches!(
            self.policy,
            PolicySlot::Stale | PolicySlot::Unresolved { .. }
        ) {
            self.resolve(anchor, effects);
        } else {
            self.schedule(anchor, now, effects);
        }
    }

    fn end(
        &mut self,
        turn: ActiveTurn,
        at: WarmInstant,
        now: WarmInstant,
        usage: Option<TurnTokenUsage>,
        effects: &mut Vec<Effect>,
    ) {
        match turn {
            ActiveTurn::Real => {
                let anchor = IdleAnchor {
                    last_real_end: at,
                    last_turn_end: at,
                    pings_sent: 0,
                };
                effects.push(Effect::PersistWarmState {
                    anchor,
                    input: None,
                    stopped: None,
                });
                self.idle(anchor, now, effects);
            }
            ActiveTurn::Warm {
                input,
                quiet_duration,
                prior,
            } => {
                let anchor = IdleAnchor {
                    last_turn_end: at,
                    pings_sent: prior.pings_sent.saturating_add(1),
                    ..prior
                };
                let record = WarmPingRecord::completed(quiet_duration, anchor.pings_sent, usage);
                let missed = record.outcome == WarmPingOutcome::Miss;
                effects.push(Effect::RecordWarmPingMetric(record));
                if missed {
                    self.stop(anchor, Reason::CacheMissed, effects);
                } else {
                    self.idle(anchor, now, effects);
                }
                let stopped = if let Phase::Cold {
                    reason:
                        reason @ (Reason::CacheMissed
                        | Reason::LatePingDropped
                        | Reason::PingBudgetExhausted { .. }),
                    ..
                } = self.phase
                {
                    Some(reason)
                } else {
                    None
                };
                effects.push(Effect::PersistWarmState {
                    anchor,
                    input: Some(input),
                    stopped,
                });
            }
        }
    }
}

pub struct SessionWarmMachine;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WarmRejection {}
impl RefusalTag for WarmRejection {
    fn refusal_tag(&self) -> &'static str {
        match *self {}
    }
}
impl StateTag for SessionWarm {
    fn state_tag(&self) -> &'static str {
        match self.phase {
            Phase::Cold { .. } => "Cold",
            Phase::ResolvingPolicy { .. } => "ResolvingPolicy",
            Phase::Armed { .. } => "Armed",
            Phase::SubmittingWarm { .. } => "SubmittingWarm",
            Phase::Busy { .. } => "Busy",
        }
    }
    fn is_terminal(&self) -> bool {
        false
    }
}
impl EventTag for Event {
    fn event_tag(&self) -> &'static str {
        match self {
            Event::HistoryRestored { .. } => "HistoryRestored",
            Event::TurnStarted { .. } => "TurnStarted",
            Event::InputJoined { .. } => "InputJoined",
            Event::TurnEnded { .. } => "TurnEnded",
            Event::PolicyInvalidated => "PolicyInvalidated",
            Event::PolicyResolved { .. } => "PolicyResolved",
            Event::TimerFired { .. } => "TimerFired",
            Event::WarmRefused { .. } => "WarmRefused",
            Event::SessionGone => "SessionGone",
        }
    }
}

impl StateMachine for SessionWarmMachine {
    type State = SessionWarm;
    type Event = Event;
    type Effect = Effect;
    type Error = WarmRejection;

    fn transition(state: &SessionWarm, event: Event) -> StateMachineResult<Self> {
        let mut next = state.clone();
        let mut effects = Vec::new();
        match event {
            Event::HistoryRestored {
                anchor,
                stopped,
                now,
            } => {
                if !matches!(state.phase, Phase::Cold { anchor: None, .. }) {
                    return Err(TransitionError::Stale);
                }
                if let Some(reason) = stopped {
                    next.stop(anchor, reason, &mut effects)
                } else {
                    next.idle(anchor, now, &mut effects)
                }
            }
            Event::TurnStarted { input } => {
                let turn = match &state.phase {
                    Phase::Busy { .. } => return Err(TransitionError::Stale),
                    Phase::SubmittingWarm {
                        input: own,
                        quiet_duration,
                        anchor,
                    } if input.as_ref() == Some(own) => ActiveTurn::Warm {
                        input: own.clone(),
                        quiet_duration: *quiet_duration,
                        prior: *anchor,
                    },
                    Phase::SubmittingWarm { .. }
                    | Phase::Armed { .. }
                    | Phase::ResolvingPolicy { .. }
                    | Phase::Cold { .. } => ActiveTurn::Real,
                };
                let turn = if let Some(index) = next
                    .pending
                    .iter()
                    .position(|(id, _, _)| Some(id) == input.as_ref())
                {
                    let (input, quiet_duration, prior) = next.pending.swap_remove(index);
                    ActiveTurn::Warm {
                        input,
                        quiet_duration,
                        prior,
                    }
                } else {
                    turn
                };
                next.advance();
                next.phase = Phase::Busy { turn };
                effects.push(Effect::Disarm);
            }
            Event::InputJoined { input } => {
                let Phase::Busy { turn } = &mut next.phase else {
                    return Err(TransitionError::Stale);
                };
                if let ActiveTurn::Warm { input: own, .. } = turn
                    && *own != input
                {
                    *turn = ActiveTurn::Real;
                }
            }
            Event::TurnEnded { at, now, usage } => {
                let Phase::Busy { turn } = &state.phase else {
                    return Err(TransitionError::Stale);
                };
                next.end(turn.clone(), at, now, usage, &mut effects);
            }
            Event::PolicyInvalidated => {
                if matches!(state.policy, PolicySlot::Fixed(_)) {
                    return Err(TransitionError::Stale);
                }
                next.policy = PolicySlot::Stale;
                effects.push(Effect::Disarm);
                match state.phase {
                    Phase::ResolvingPolicy { anchor, .. } => {
                        next.phase = Phase::ResolvingPolicy {
                            anchor,
                            refresh_queued: true,
                        }
                    }
                    Phase::Cold {
                        anchor: Some(anchor),
                        reason: Reason::PolicyDisabled | Reason::PolicyStale,
                    }
                    | Phase::Armed { anchor, .. } => next.resolve(anchor, &mut effects),
                    Phase::SubmittingWarm {
                        ref input,
                        quiet_duration,
                        anchor,
                    } => {
                        next.pending.push((input.clone(), quiet_duration, anchor));
                        next.resolve(anchor, &mut effects);
                    }
                    Phase::Busy { .. } | Phase::Cold { .. } => {}
                }
            }
            Event::PolicyResolved {
                epoch,
                resolved,
                now,
            } => {
                let Phase::ResolvingPolicy {
                    anchor,
                    refresh_queued,
                } = state.phase
                else {
                    return Err(TransitionError::Stale);
                };
                if epoch != state.epoch {
                    return Err(TransitionError::Stale);
                }
                if refresh_queued {
                    next.resolve(anchor, &mut effects)
                } else {
                    if let Some(value) = resolved {
                        next.policy = value.map_or(PolicySlot::Disabled, PolicySlot::Enabled)
                    }
                    next.schedule(anchor, now, &mut effects);
                }
            }
            Event::TimerFired { epoch, input, now } => {
                let Phase::Armed { anchor, .. } = state.phase else {
                    return Err(TransitionError::Stale);
                };
                if epoch != state.epoch {
                    return Err(TransitionError::Stale);
                }
                let cadence = state.policy.cadence().ok_or(TransitionError::Stale)?;
                let quiet_duration = now.elapsed_since(anchor.last_turn_end);
                if next.budget_exhausted(anchor, cadence) {
                    next.stop(
                        anchor,
                        Reason::PingBudgetExhausted {
                            pings_sent: anchor.pings_sent,
                        },
                        &mut effects,
                    );
                } else if !next.pending.is_empty() {
                    next.stop(anchor, Reason::WarmRefused, &mut effects);
                } else if quiet_duration < cadence.every {
                    next.schedule(anchor, now, &mut effects);
                } else if quiet_duration.saturating_sub(cadence.every)
                    > missed_fire_grace(cadence.every)
                {
                    next.stop(anchor, Reason::LatePingDropped, &mut effects);
                } else {
                    next.phase = Phase::SubmittingWarm {
                        input: input.clone(),
                        quiet_duration,
                        anchor,
                    };
                    effects.push(Effect::SubmitWarm {
                        input,
                        previous_pings: anchor.pings_sent,
                    });
                }
            }
            Event::WarmRefused { input } => {
                if let Some(index) = next.pending.iter().position(|(id, _, _)| id == &input) {
                    next.pending.swap_remove(index);
                    return Ok((next, effects));
                }
                let Phase::SubmittingWarm {
                    input: own, anchor, ..
                } = &state.phase
                else {
                    return Err(TransitionError::Stale);
                };
                if *own != input {
                    return Err(TransitionError::Stale);
                }
                next.stop(*anchor, Reason::WarmRefused, &mut effects);
            }
            Event::SessionGone => {
                next.pending.clear();
                next.advance();
                next.phase = Phase::Cold {
                    reason: Reason::NeverRan,
                    anchor: None,
                };
                effects.push(Effect::Disarm);
            }
        }
        Ok((next, effects))
    }
    fn transitions() -> &'static [Transition] {
        TRANSITIONS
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
    edge("Cold", "HistoryRestored", "Cold"),
    edge("Cold", "HistoryRestored", "ResolvingPolicy"),
    edge("Cold", "HistoryRestored", "Armed"),
    edge("Cold", "TurnStarted", "Busy"),
    edge("ResolvingPolicy", "TurnStarted", "Busy"),
    edge("Armed", "TurnStarted", "Busy"),
    edge("SubmittingWarm", "TurnStarted", "Busy"),
    edge("Busy", "InputJoined", "Busy"),
    edge("Busy", "TurnEnded", "Cold"),
    edge("Busy", "TurnEnded", "ResolvingPolicy"),
    edge("Busy", "TurnEnded", "Armed"),
    edge("Cold", "PolicyInvalidated", "Cold"),
    edge("Cold", "PolicyInvalidated", "ResolvingPolicy"),
    edge("Armed", "PolicyInvalidated", "ResolvingPolicy"),
    edge("SubmittingWarm", "PolicyInvalidated", "ResolvingPolicy"),
    edge("Busy", "PolicyInvalidated", "Busy"),
    edge("ResolvingPolicy", "PolicyInvalidated", "ResolvingPolicy"),
    edge("ResolvingPolicy", "PolicyResolved", "Cold"),
    edge("ResolvingPolicy", "PolicyResolved", "ResolvingPolicy"),
    edge("ResolvingPolicy", "PolicyResolved", "Armed"),
    edge("Armed", "TimerFired", "Cold"),
    edge("Armed", "TimerFired", "SubmittingWarm"),
    edge("Armed", "TimerFired", "Armed"),
    edge("SubmittingWarm", "WarmRefused", "Cold"),
    edge("SubmittingWarm", "WarmRefused", "SubmittingWarm"),
    edge("Armed", "WarmRefused", "Armed"),
    edge("Busy", "WarmRefused", "Busy"),
    edge("ResolvingPolicy", "WarmRefused", "ResolvingPolicy"),
    edge("Cold", "WarmRefused", "Cold"),
    edge("Cold", "SessionGone", "Cold"),
    edge("ResolvingPolicy", "SessionGone", "Cold"),
    edge("Armed", "SessionGone", "Cold"),
    edge("SubmittingWarm", "SessionGone", "Cold"),
    edge("Busy", "SessionGone", "Cold"),
];

#[cfg(test)]
#[path = "session_warm_machine_test.rs"]
mod tests;
