//! The pool's pure lifecycle for one account's ACP door.
#![deny(clippy::wildcard_enum_match_arm)]

use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub struct DoorEpoch(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountSlotState {
    Live {
        revision: i64,
        door_epoch: DoorEpoch,
        attached_generation: u64,
    },
    Replacing {
        target_revision: i64,
        next_door_epoch: DoorEpoch,
        next_door_exited: bool,
    },
    Retired {
        revision: i64,
        last_door_epoch: Option<DoorEpoch>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountSlotEvent {
    DispatchRequested {
        revision: i64,
        next_door_epoch: DoorEpoch,
        endpoint_retired: bool,
    },
    ReplacementSucceeded {
        door_epoch: DoorEpoch,
        attachment_generation: u64,
    },
    ReplacementFailed {
        door_epoch: DoorEpoch,
    },
    ProcessExited {
        door_epoch: DoorEpoch,
    },
    EndpointAttachmentUpdated {
        attachment_generation: u64,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountSlotEffect {
    UseExistingDoor {
        door_epoch: DoorEpoch,
    },
    RetireDoor {
        door_epoch: DoorEpoch,
    },
    StartReplacement {
        target_revision: i64,
        next_door_epoch: DoorEpoch,
    },
    AttachCurrentEndpointHooks {
        door_epoch: DoorEpoch,
        attachment_generation: u64,
    },
    CheckEndpointRetired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountSlotRefusal {
    EndpointRetired,
    RuntimeRetired,
    StaleRevision,
    ReplacementInProgress,
    PassiveDoorNotLive,
}

impl StateTag for AccountSlotState {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Live { .. } => "live",
            Self::Replacing { .. } => "replacing",
            Self::Retired { .. } => "retired",
        }
    }

    fn is_terminal(&self) -> bool {
        // Retirement is reversible until the whole endpoint retires.
        false
    }
}

impl EventTag for AccountSlotEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::DispatchRequested { .. } => "dispatch_requested",
            Self::ReplacementSucceeded { .. } => "replacement_succeeded",
            Self::ReplacementFailed { .. } => "replacement_failed",
            Self::ProcessExited { .. } => "process_exited",
            Self::EndpointAttachmentUpdated { .. } => "endpoint_attachment_updated",
        }
    }
}

impl RefusalTag for AccountSlotRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::EndpointRetired => "endpoint_retired",
            Self::RuntimeRetired => "runtime_retired",
            Self::StaleRevision => "stale_revision",
            Self::ReplacementInProgress => "replacement_in_progress",
            Self::PassiveDoorNotLive => "passive_door_not_live",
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
    edge("live", "dispatch_requested", "live"),
    edge("live", "dispatch_requested", "replacing"),
    edge("retired", "dispatch_requested", "replacing"),
    edge("replacing", "replacement_succeeded", "live"),
    edge("replacing", "replacement_succeeded", "retired"),
    edge("replacing", "replacement_failed", "retired"),
    edge("replacing", "process_exited", "replacing"),
    edge("live", "process_exited", "retired"),
    edge("live", "endpoint_attachment_updated", "live"),
    edge("replacing", "endpoint_attachment_updated", "replacing"),
    edge("retired", "endpoint_attachment_updated", "retired"),
];

pub struct AccountSlotMachine;

impl AccountSlotMachine {
    pub fn live_at_boot(
        revision: i64,
        door_epoch: DoorEpoch,
        attached_generation: u64,
    ) -> AccountSlotState {
        AccountSlotState::Live {
            revision,
            door_epoch,
            attached_generation,
        }
    }

    pub fn retired_at_boot(revision: i64) -> AccountSlotState {
        AccountSlotState::Retired {
            revision,
            last_door_epoch: None,
        }
    }

    pub fn passive_live_door(
        state: &AccountSlotState,
    ) -> Result<(i64, DoorEpoch), AccountSlotRefusal> {
        match *state {
            AccountSlotState::Live {
                revision,
                door_epoch,
                ..
            } => Ok((revision, door_epoch)),
            AccountSlotState::Replacing { .. } | AccountSlotState::Retired { .. } => {
                Err(AccountSlotRefusal::PassiveDoorNotLive)
            }
        }
    }
}

fn replacing(revision: i64, next_door_epoch: DoorEpoch) -> AccountSlotState {
    AccountSlotState::Replacing {
        target_revision: revision,
        next_door_epoch,
        next_door_exited: false,
    }
}

impl StateMachine for AccountSlotMachine {
    type State = AccountSlotState;
    type Event = AccountSlotEvent;
    type Effect = AccountSlotEffect;
    type Error = AccountSlotRefusal;

    fn transition(state: &Self::State, event: Self::Event) -> StateMachineResult<Self> {
        use AccountSlotEffect as Effect;
        use AccountSlotEvent as Event;
        use AccountSlotRefusal as Refusal;
        use AccountSlotState as State;

        match (*state, event) {
            (
                _,
                Event::DispatchRequested {
                    endpoint_retired: true,
                    ..
                },
            ) => Err(TransitionError::Domain(Refusal::EndpointRetired)),
            (
                State::Live {
                    revision,
                    door_epoch,
                    ..
                },
                Event::DispatchRequested {
                    revision: requested,
                    next_door_epoch,
                    endpoint_retired: false,
                },
            ) => match requested.cmp(&revision) {
                std::cmp::Ordering::Equal => {
                    Ok((*state, vec![Effect::UseExistingDoor { door_epoch }]))
                }
                std::cmp::Ordering::Greater => Ok((
                    replacing(requested, next_door_epoch),
                    vec![
                        Effect::RetireDoor { door_epoch },
                        Effect::StartReplacement {
                            target_revision: requested,
                            next_door_epoch,
                        },
                    ],
                )),
                std::cmp::Ordering::Less => Err(TransitionError::Domain(Refusal::StaleRevision)),
            },
            (
                State::Retired { revision, .. },
                Event::DispatchRequested {
                    revision: requested,
                    next_door_epoch,
                    endpoint_retired: false,
                },
            ) => {
                if requested <= revision {
                    return Err(TransitionError::Domain(Refusal::RuntimeRetired));
                }
                Ok((
                    replacing(requested, next_door_epoch),
                    vec![Effect::StartReplacement {
                        target_revision: requested,
                        next_door_epoch,
                    }],
                ))
            }
            (
                State::Replacing { .. },
                Event::DispatchRequested {
                    endpoint_retired: false,
                    ..
                },
            ) => Err(TransitionError::Domain(Refusal::ReplacementInProgress)),
            (
                State::Replacing {
                    target_revision,
                    next_door_epoch,
                    next_door_exited,
                },
                Event::ReplacementSucceeded {
                    door_epoch,
                    attachment_generation,
                },
            ) => {
                if next_door_epoch != door_epoch {
                    return Err(TransitionError::Stale);
                }
                if next_door_exited {
                    Ok((
                        State::Retired {
                            revision: target_revision,
                            last_door_epoch: Some(door_epoch),
                        },
                        vec![
                            Effect::RetireDoor { door_epoch },
                            Effect::CheckEndpointRetired,
                        ],
                    ))
                } else {
                    Ok((
                        State::Live {
                            revision: target_revision,
                            door_epoch,
                            attached_generation: attachment_generation,
                        },
                        vec![Effect::AttachCurrentEndpointHooks {
                            door_epoch,
                            attachment_generation,
                        }],
                    ))
                }
            }
            (
                State::Replacing {
                    target_revision,
                    next_door_epoch,
                    ..
                },
                Event::ReplacementFailed { door_epoch },
            ) if next_door_epoch == door_epoch => Ok((
                State::Retired {
                    revision: target_revision,
                    last_door_epoch: None,
                },
                vec![Effect::CheckEndpointRetired],
            )),
            (
                State::Replacing {
                    target_revision,
                    next_door_epoch,
                    next_door_exited: false,
                },
                Event::ProcessExited { door_epoch },
            ) if next_door_epoch == door_epoch => Ok((
                State::Replacing {
                    target_revision,
                    next_door_epoch,
                    next_door_exited: true,
                },
                vec![],
            )),
            (
                State::Live {
                    revision,
                    door_epoch,
                    ..
                },
                Event::ProcessExited { door_epoch: exited },
            ) if door_epoch == exited => Ok((
                State::Retired {
                    revision,
                    last_door_epoch: Some(door_epoch),
                },
                vec![
                    Effect::RetireDoor { door_epoch },
                    Effect::CheckEndpointRetired,
                ],
            )),
            (
                State::Live {
                    revision,
                    door_epoch,
                    attached_generation,
                },
                Event::EndpointAttachmentUpdated {
                    attachment_generation,
                },
            ) if attachment_generation > attached_generation => Ok((
                State::Live {
                    revision,
                    door_epoch,
                    attached_generation: attachment_generation,
                },
                vec![Effect::AttachCurrentEndpointHooks {
                    door_epoch,
                    attachment_generation,
                }],
            )),
            (
                State::Replacing { .. } | State::Retired { .. },
                Event::EndpointAttachmentUpdated { .. },
            ) => Ok((*state, vec![])),
            (
                State::Live { .. },
                Event::ReplacementSucceeded { .. }
                | Event::ReplacementFailed { .. }
                | Event::ProcessExited { .. }
                | Event::EndpointAttachmentUpdated { .. },
            )
            | (
                State::Replacing { .. },
                Event::ReplacementFailed { .. } | Event::ProcessExited { .. },
            )
            | (
                State::Retired { .. },
                Event::ReplacementSucceeded { .. }
                | Event::ReplacementFailed { .. }
                | Event::ProcessExited { .. },
            ) => Err(TransitionError::Stale),
        }
    }

    fn transitions() -> &'static [Transition] {
        TRANSITIONS
    }
}

#[cfg(test)]
#[path = "account_slot_machine_test.rs"]
mod tests;
