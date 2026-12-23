use crate::{AccountRefusal, edge, not_allowed};
use state_machine_core::{
    EventTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use switchboard_account_contracts::DoorEpoch;

pub struct ProfileRuntimeLifecycleMachine;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeState {
    // A clean shutdown must not let a later runtime reuse the old door.
    Stopped {
        last_epoch: DoorEpoch,
    },
    Starting {
        epoch: DoorEpoch,
    },
    Ready {
        epoch: DoorEpoch,
    },
    Unhealthy {
        last_epoch: DoorEpoch,
        backoff_until_ms: i64,
    },
    Stopping {
        epoch: DoorEpoch,
    },
}

impl RuntimeState {
    pub fn initial() -> Self {
        Self::Stopped {
            last_epoch: DoorEpoch::initial(),
        }
    }

    pub fn current_epoch(self) -> DoorEpoch {
        match self {
            Self::Stopped { last_epoch } | Self::Unhealthy { last_epoch, .. } => last_epoch,
            Self::Starting { epoch } | Self::Ready { epoch } | Self::Stopping { epoch } => epoch,
        }
    }

    pub fn is_epoch_alive(self, expected: DoorEpoch) -> bool {
        matches!(self, Self::Ready { epoch } if epoch == expected)
    }

    /// Whether a new session may be placed on this door now. A stopped door
    /// starts on demand; a crashed door waits out its backoff; a stopping door
    /// takes nothing new.
    pub fn new_session_availability(self, now_ms: i64) -> DoorAvailability {
        match self {
            Self::Stopped { .. } | Self::Starting { .. } | Self::Ready { .. } => DoorAvailability {
                serves_new_sessions: true,
                cooldown_until_ms: None,
            },
            Self::Unhealthy {
                backoff_until_ms, ..
            } => DoorAvailability {
                serves_new_sessions: now_ms >= backoff_until_ms,
                cooldown_until_ms: (backoff_until_ms > now_ms).then_some(backoff_until_ms),
            },
            Self::Stopping { .. } => DoorAvailability {
                serves_new_sessions: false,
                cooldown_until_ms: None,
            },
        }
    }
}

/// What selection may assume about one profile's door at one instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoorAvailability {
    pub serves_new_sessions: bool,
    pub cooldown_until_ms: Option<i64>,
}

impl StateTag for RuntimeState {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Stopped { .. } => "stopped",
            Self::Starting { .. } => "starting",
            Self::Ready { .. } => "ready",
            Self::Unhealthy { .. } => "unhealthy",
            Self::Stopping { .. } => "stopping",
        }
    }
    fn is_terminal(&self) -> bool {
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeEvent {
    Spawn {
        now_ms: i64,
    },
    Started {
        epoch: DoorEpoch,
    },
    Crash {
        epoch: DoorEpoch,
        backoff_until_ms: i64,
    },
    Stop {
        epoch: DoorEpoch,
    },
    Stopped {
        epoch: DoorEpoch,
    },
}

impl EventTag for RuntimeEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Spawn { .. } => "spawn",
            Self::Started { .. } => "started",
            Self::Crash { .. } => "crash",
            Self::Stop { .. } => "stop",
            Self::Stopped { .. } => "stopped",
        }
    }
}

impl StateMachine for ProfileRuntimeLifecycleMachine {
    type State = RuntimeState;
    type Event = RuntimeEvent;
    type Error = AccountRefusal;
    type Effect = ();

    fn transition(state: &Self::State, event: Self::Event) -> StateMachineResult<Self> {
        use RuntimeEvent as E;
        use RuntimeState as S;
        let last_epoch = state.current_epoch();
        match event {
            E::Started { epoch }
            | E::Crash { epoch, .. }
            | E::Stop { epoch }
            | E::Stopped { epoch } => {
                if epoch != last_epoch {
                    return Err(TransitionError::Stale);
                }
            }
            E::Spawn { .. } => {}
        }
        let next = match (state, event) {
            (
                S::Unhealthy {
                    backoff_until_ms, ..
                },
                E::Spawn { now_ms },
            ) if now_ms < *backoff_until_ms => {
                return Err(TransitionError::Domain(AccountRefusal::RestartBackoff));
            }
            (S::Stopped { .. } | S::Unhealthy { .. }, E::Spawn { .. }) => S::Starting {
                epoch: last_epoch
                    .next()
                    .ok_or(TransitionError::Domain(AccountRefusal::EpochExhausted))?,
            },
            (S::Starting { .. }, E::Started { epoch }) => S::Ready { epoch },
            (S::Starting { .. } | S::Ready { .. }, E::Stop { epoch }) => S::Stopping { epoch },
            (
                S::Starting { .. } | S::Ready { .. } | S::Stopping { .. },
                E::Crash {
                    backoff_until_ms, ..
                },
            ) => S::Unhealthy {
                last_epoch,
                backoff_until_ms,
            },
            (S::Stopping { .. }, E::Stopped { .. }) => S::Stopped { last_epoch },
            (
                S::Stopped { .. } | S::Unhealthy { .. },
                E::Started { .. } | E::Stop { .. } | E::Crash { .. } | E::Stopped { .. },
            )
            | (S::Starting { .. } | S::Ready { .. }, E::Spawn { .. } | E::Stopped { .. })
            | (S::Ready { .. }, E::Started { .. })
            | (S::Stopping { .. }, E::Spawn { .. } | E::Started { .. } | E::Stop { .. }) => {
                return Err(not_allowed(state, &event));
            }
        };
        Ok((next, vec![]))
    }

    fn transitions() -> &'static [Transition] {
        const TABLE: &[Transition] = &[
            edge("stopped", "spawn", "starting"),
            edge("unhealthy", "spawn", "starting"),
            edge("starting", "started", "ready"),
            edge("starting", "stop", "stopping"),
            edge("ready", "stop", "stopping"),
            edge("stopping", "stopped", "stopped"),
            edge("starting", "crash", "unhealthy"),
            edge("ready", "crash", "unhealthy"),
            edge("stopping", "crash", "unhealthy"),
        ];
        TABLE
    }
}

#[cfg(test)]
#[path = "runtime_lifecycle_machine_test.rs"]
mod tests;
