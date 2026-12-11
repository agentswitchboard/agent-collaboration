#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! E4 Connected Account access lifecycle (`mcp_connected_accounts.access_state`,
//! `switchboard-mcp-portal` program design §6; D8, Sol F03). The 1:1 mirror of
//! `packages/state-machine-core/src/account-access-machine.ts`.
//!
//! - `StartCeremony` records the sole ceremony allowed to activate, replacing
//!   any unactivated competitor. A live reconnect keeps the account connected on
//!   its current generation; a new or disconnected account waits in replacing.
//! - `ActivateAccount` first recognises a lost-ack retry of the exact last
//!   activation (`AlreadyActivated`), then applies one CAS: the pending
//!   ceremony, the expected prior generation, and replacing or connected.
//!   Anything else is `StaleOrCancelledCeremony`.
//! - `DisconnectAccount` bumps the generation and clears the pending ceremony in
//!   the same step, so no delayed callback revives the account.
//! - `CompleteDisconnect` applies only at the exact disconnect generation, so a
//!   late completion never moves a newer connected generation back.
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use workspace_model::mcp_control_plane::McpCeremonyId;

/// Where one account's access stands, with the generation that fences Vault,
/// callbacks and pending approvals.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum McpAccountAccessStatus {
    Replacing {
        generation: i64,
        pending_ceremony: McpCeremonyId,
        last_activated: Option<McpCeremonyId>,
    },
    Connected {
        generation: i64,
        pending_ceremony: Option<McpCeremonyId>,
        last_activated: Option<McpCeremonyId>,
    },
    Disconnecting {
        generation: i64,
        last_activated: Option<McpCeremonyId>,
    },
    Disconnected {
        generation: i64,
        last_activated: Option<McpCeremonyId>,
    },
}

impl McpAccountAccessStatus {
    /// The state Central creates for a brand-new account at ceremony start.
    #[must_use]
    pub const fn new_awaiting_ceremony(ceremony: McpCeremonyId) -> Self {
        Self::Replacing {
            generation: 0,
            pending_ceremony: ceremony,
            last_activated: None,
        }
    }

    #[must_use]
    pub const fn generation(&self) -> i64 {
        match self {
            Self::Replacing { generation, .. }
            | Self::Connected { generation, .. }
            | Self::Disconnecting { generation, .. }
            | Self::Disconnected { generation, .. } => *generation,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum McpAccountAccessEvent {
    StartCeremony {
        ceremony: McpCeremonyId,
    },
    ActivateAccount {
        ceremony: McpCeremonyId,
        expected_prior_generation: i64,
        target_generation: i64,
    },
    DisconnectAccount,
    CompleteDisconnect {
        disconnect_generation: i64,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum McpAccountAccessEffect {
    CeremonyPrepared {
        ceremony: McpCeremonyId,
        expected_prior_generation: i64,
        target_generation: i64,
    },
    Activated {
        ceremony: McpCeremonyId,
        generation: i64,
    },
    /// A lost-ack retry of the exact last activation: nothing changes.
    AlreadyActivated {
        ceremony: McpCeremonyId,
        generation: i64,
    },
    PurgeCredential {
        disconnect_generation: i64,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum McpAccountAccessRefusal {
    StaleOrCancelledCeremony,
    AlreadyDisconnecting,
    StaleDisconnectCompletion,
}

impl StateTag for McpAccountAccessStatus {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Replacing { .. } => "replacing",
            Self::Connected { .. } => "connected",
            Self::Disconnecting { .. } => "disconnecting",
            Self::Disconnected { .. } => "disconnected",
        }
    }

    fn is_terminal(&self) -> bool {
        false
    }
}

impl EventTag for McpAccountAccessEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::StartCeremony { .. } => "start_ceremony",
            Self::ActivateAccount { .. } => "activate_account",
            Self::DisconnectAccount => "disconnect_account",
            Self::CompleteDisconnect { .. } => "complete_disconnect",
        }
    }
}

impl RefusalTag for McpAccountAccessRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::StaleOrCancelledCeremony => "stale_or_cancelled_ceremony",
            Self::AlreadyDisconnecting => "already_disconnecting",
            Self::StaleDisconnectCompletion => "stale_disconnect_completion",
        }
    }
}

/// The account access machine.
pub struct McpAccountAccessMachine;

type Result_ = StateMachineResult<McpAccountAccessMachine>;

fn moved(next: McpAccountAccessStatus, effects: Vec<McpAccountAccessEffect>) -> Result_ {
    Ok((next, effects))
}

fn refused(refusal: McpAccountAccessRefusal) -> Result_ {
    Err(TransitionError::Domain(refusal))
}

fn not_allowed(status: &McpAccountAccessStatus, event: &McpAccountAccessEvent) -> Result_ {
    Err(TransitionError::NotAllowed {
        state: status.state_tag(),
        event: event.event_tag(),
    })
}

fn prepared(ceremony: McpCeremonyId, generation: i64) -> McpAccountAccessEffect {
    McpAccountAccessEffect::CeremonyPrepared {
        ceremony,
        expected_prior_generation: generation,
        target_generation: generation.saturating_add(1),
    }
}

fn start_ceremony(status: &McpAccountAccessStatus, ceremony: McpCeremonyId) -> Result_ {
    use McpAccountAccessStatus as Status;
    match status {
        Status::Replacing {
            generation,
            last_activated,
            ..
        } => moved(
            Status::Replacing {
                generation: *generation,
                pending_ceremony: ceremony.clone(),
                last_activated: last_activated.clone(),
            },
            vec![prepared(ceremony, *generation)],
        ),
        // A live reconnect keeps the working generation usable until the new one activates.
        Status::Connected {
            generation,
            last_activated,
            ..
        } => moved(
            Status::Connected {
                generation: *generation,
                pending_ceremony: Some(ceremony.clone()),
                last_activated: last_activated.clone(),
            },
            vec![prepared(ceremony, *generation)],
        ),
        Status::Disconnected {
            generation,
            last_activated,
        } => moved(
            Status::Replacing {
                generation: *generation,
                pending_ceremony: ceremony.clone(),
                last_activated: last_activated.clone(),
            },
            vec![prepared(ceremony, *generation)],
        ),
        Status::Disconnecting { .. } => {
            not_allowed(status, &McpAccountAccessEvent::StartCeremony { ceremony })
        }
    }
}

fn activate(
    status: &McpAccountAccessStatus,
    ceremony: McpCeremonyId,
    expected_prior_generation: i64,
    target_generation: i64,
) -> Result_ {
    use McpAccountAccessStatus as Status;
    if let Status::Connected {
        generation,
        last_activated: Some(last),
        ..
    } = status
        && *generation == target_generation
        && last == &ceremony
    {
        return moved(
            status.clone(),
            vec![McpAccountAccessEffect::AlreadyActivated {
                ceremony,
                generation: *generation,
            }],
        );
    }
    let pending = match status {
        Status::Replacing {
            pending_ceremony, ..
        } => Some(pending_ceremony),
        Status::Connected {
            pending_ceremony, ..
        } => pending_ceremony.as_ref(),
        Status::Disconnecting { .. } | Status::Disconnected { .. } => None,
    };
    if pending == Some(&ceremony)
        && status.generation() == expected_prior_generation
        && target_generation == expected_prior_generation.saturating_add(1)
    {
        return moved(
            Status::Connected {
                generation: target_generation,
                pending_ceremony: None,
                last_activated: Some(ceremony.clone()),
            },
            vec![McpAccountAccessEffect::Activated {
                ceremony,
                generation: target_generation,
            }],
        );
    }
    refused(McpAccountAccessRefusal::StaleOrCancelledCeremony)
}

impl StateMachine for McpAccountAccessMachine {
    type State = McpAccountAccessStatus;
    type Event = McpAccountAccessEvent;
    type Effect = McpAccountAccessEffect;
    type Error = McpAccountAccessRefusal;

    fn transition(status: &McpAccountAccessStatus, event: McpAccountAccessEvent) -> Result_ {
        use McpAccountAccessEvent as Event;
        use McpAccountAccessStatus as Status;
        match event {
            Event::StartCeremony { ceremony } => start_ceremony(status, ceremony),
            Event::ActivateAccount {
                ceremony,
                expected_prior_generation,
                target_generation,
            } => activate(
                status,
                ceremony,
                expected_prior_generation,
                target_generation,
            ),
            Event::DisconnectAccount => match status {
                Status::Replacing {
                    generation,
                    last_activated,
                    ..
                }
                | Status::Connected {
                    generation,
                    last_activated,
                    ..
                } => {
                    let disconnect_generation = generation.saturating_add(1);
                    moved(
                        Status::Disconnecting {
                            generation: disconnect_generation,
                            last_activated: last_activated.clone(),
                        },
                        vec![McpAccountAccessEffect::PurgeCredential {
                            disconnect_generation,
                        }],
                    )
                }
                Status::Disconnecting { .. } => {
                    refused(McpAccountAccessRefusal::AlreadyDisconnecting)
                }
                Status::Disconnected { .. } => not_allowed(status, &Event::DisconnectAccount),
            },
            Event::CompleteDisconnect {
                disconnect_generation,
            } => match status {
                Status::Disconnecting {
                    generation,
                    last_activated,
                } if *generation == disconnect_generation => moved(
                    Status::Disconnected {
                        generation: *generation,
                        last_activated: last_activated.clone(),
                    },
                    Vec::new(),
                ),
                Status::Disconnecting { .. }
                | Status::Replacing { .. }
                | Status::Connected { .. } => {
                    refused(McpAccountAccessRefusal::StaleDisconnectCompletion)
                }
                Status::Disconnected { .. } => not_allowed(
                    status,
                    &Event::CompleteDisconnect {
                        disconnect_generation,
                    },
                ),
            },
        }
    }

    fn transitions() -> &'static [Transition] {
        const fn step(from: &'static str, event: &'static str, to: &'static str) -> Transition {
            Transition {
                from,
                event,
                to,
                terminal: false,
            }
        }
        const TABLE: &[Transition] = &[
            step("replacing", "start_ceremony", "replacing"),
            step("connected", "start_ceremony", "connected"),
            step("disconnected", "start_ceremony", "replacing"),
            step("replacing", "activate_account", "connected"),
            step("connected", "activate_account", "connected"),
            step("replacing", "disconnect_account", "disconnecting"),
            step("connected", "disconnect_account", "disconnecting"),
            step("disconnecting", "complete_disconnect", "disconnected"),
        ];
        TABLE
    }
}

impl McpAccountAccessMachine {
    /// Apply one event: the next status and its effects, or why nothing moved.
    pub fn apply(
        status: &McpAccountAccessStatus,
        event: McpAccountAccessEvent,
    ) -> Result<(McpAccountAccessStatus, Vec<McpAccountAccessEffect>), McpAccountAccessOutcomeError>
    {
        <Self as StateMachine>::transition(status, event).map_err(|error| match error {
            TransitionError::Domain(refusal) => McpAccountAccessOutcomeError::Refused(refusal),
            TransitionError::NotAllowed { .. } | TransitionError::Stale => {
                McpAccountAccessOutcomeError::NotAllowed
            }
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum McpAccountAccessOutcomeError {
    Refused(McpAccountAccessRefusal),
    NotAllowed,
}

#[cfg(test)]
#[path = "mcp_account_access_machine_test.rs"]
mod tests;
