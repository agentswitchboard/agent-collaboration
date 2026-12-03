#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Pure bilateral workspace-collaboration governance state machine (`workspace-collaboration/D1`,
//! `approvals/D37`). Zero IO, zero ambient clocks: timestamps are injected with each proposal/event.
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use workspace_model::workspace_collaboration_wire::{
    CanonicalWorkspacePair, CollaborationCaller, CollaborationSide, CollaborationViewSeed,
    WorkspaceCollaborationRefusal, WorkspaceCollaborationState, WorkspaceCollaborationView,
    WorkspaceCollaborationViewError, WorkspacePairError,
};
use workspace_model::{PersonId, Timestamp, WorkspaceCollaborationId, WorkspaceId};

/// Recorded peer-workspace acceptance metadata once a collaboration becomes active.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CollaborationAcceptance {
    pub accepted_by_workspace_id: WorkspaceId,
    pub accepted_by_person_id: PersonId,
    pub accepted_at: Timestamp,
}

/// Lifecycle phase of one bilateral collaboration record (`Proposed -> Active -> Revoked`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkspaceCollaborationPhase {
    Proposed,
    Active {
        accepted_by_workspace_id: WorkspaceId,
        accepted_by_person_id: PersonId,
        accepted_at: Timestamp,
    },
    Revoked {
        accepted: Option<CollaborationAcceptance>,
        revoked_by_workspace_id: WorkspaceId,
        revoked_by_person_id: PersonId,
        revoked_at: Timestamp,
    },
}

/// Input required to propose a new bilateral workspace collaboration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BilateralProposalInput {
    pub collaboration_id: WorkspaceCollaborationId,
    pub caller: CollaborationCaller,
    pub proposing_workspace_id: WorkspaceId,
    pub peer_workspace_id: WorkspaceId,
    pub at: Timestamp,
}

/// Validated state of one bilateral workspace collaboration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceCollaborationRecord {
    collaboration_id: WorkspaceCollaborationId,
    pair: CanonicalWorkspacePair,
    proposed_by_side: CollaborationSide,
    proposed_by_person_id: PersonId,
    created_at: Timestamp,
    updated_at: Timestamp,
    phase: WorkspaceCollaborationPhase,
}

impl WorkspaceCollaborationRecord {
    /// Create a new bilateral collaboration in the `Proposed` state.
    pub fn propose(
        input: BilateralProposalInput,
    ) -> Result<(Self, WorkspaceCollaborationEffect), WorkspaceCollaborationRefusal> {
        let person_id = match input.caller {
            CollaborationCaller::Person { person_id } => person_id,
            CollaborationCaller::Session { .. } => {
                return Err(WorkspaceCollaborationRefusal::PersonCallerRequired {});
            }
        };
        let pair = CanonicalWorkspacePair::new(
            input.proposing_workspace_id.clone(),
            input.peer_workspace_id,
        )
        .map_err(|error| match error {
            WorkspacePairError::SameWorkspace | WorkspacePairError::NonCanonicalOrder => {
                WorkspaceCollaborationRefusal::SameWorkspaceNotAllowed {
                    workspace_id: input.proposing_workspace_id.clone(),
                }
            }
        })?;
        let proposed_by_side = if &input.proposing_workspace_id == pair.workspace_a_id() {
            CollaborationSide::SideA
        } else {
            CollaborationSide::SideB
        };
        let record = Self {
            collaboration_id: input.collaboration_id,
            pair,
            proposed_by_side,
            proposed_by_person_id: person_id,
            created_at: input.at,
            updated_at: input.at,
            phase: WorkspaceCollaborationPhase::Proposed,
        };
        Ok((record, WorkspaceCollaborationEffect::RecordProposed))
    }

    #[must_use]
    pub fn collaboration_id(&self) -> &WorkspaceCollaborationId {
        &self.collaboration_id
    }

    #[must_use]
    pub fn pair(&self) -> &CanonicalWorkspacePair {
        &self.pair
    }

    #[must_use]
    pub fn proposed_by_side(&self) -> CollaborationSide {
        self.proposed_by_side
    }

    #[must_use]
    pub fn proposed_by_workspace_id(&self) -> &WorkspaceId {
        self.pair.workspace_for(self.proposed_by_side)
    }

    #[must_use]
    pub fn proposed_by_person_id(&self) -> &PersonId {
        &self.proposed_by_person_id
    }

    #[must_use]
    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }

    #[must_use]
    pub fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    #[must_use]
    pub fn phase(&self) -> &WorkspaceCollaborationPhase {
        &self.phase
    }

    #[must_use]
    pub const fn state(&self) -> WorkspaceCollaborationState {
        match self.phase {
            WorkspaceCollaborationPhase::Proposed => WorkspaceCollaborationState::Proposed,
            WorkspaceCollaborationPhase::Active { .. } => WorkspaceCollaborationState::Active,
            WorkspaceCollaborationPhase::Revoked { .. } => WorkspaceCollaborationState::Revoked,
        }
    }

    /// Convert into the validated wire view. Infallible because machine state preserves every invariant.
    #[must_use]
    pub fn to_view(&self) -> WorkspaceCollaborationView {
        let seed = CollaborationViewSeed {
            collaboration_id: self.collaboration_id.clone(),
            pair: self.pair.clone(),
            proposed_by_side: self.proposed_by_side,
            proposed_by_person_id: self.proposed_by_person_id.clone(),
            created_at: self.created_at,
            updated_at: self.updated_at,
        };
        match &self.phase {
            WorkspaceCollaborationPhase::Proposed => WorkspaceCollaborationView::proposed(seed),
            WorkspaceCollaborationPhase::Active {
                accepted_by_person_id,
                accepted_at,
                ..
            } => WorkspaceCollaborationView::active(
                seed,
                accepted_by_person_id.clone(),
                *accepted_at,
            ),
            WorkspaceCollaborationPhase::Revoked {
                accepted,
                revoked_by_workspace_id,
                revoked_by_person_id,
                revoked_at,
            } => {
                let revoked_by_side = if revoked_by_workspace_id == self.pair.workspace_a_id() {
                    CollaborationSide::SideA
                } else {
                    CollaborationSide::SideB
                };
                let accepted_pair = accepted
                    .as_ref()
                    .map(|item| (item.accepted_by_person_id.clone(), item.accepted_at));
                WorkspaceCollaborationView::revoked(
                    seed,
                    accepted_pair,
                    revoked_by_side,
                    revoked_by_person_id.clone(),
                    *revoked_at,
                )
            }
        }
    }
}

impl TryFrom<WorkspaceCollaborationView> for WorkspaceCollaborationRecord {
    type Error = WorkspaceCollaborationViewError;

    fn try_from(view: WorkspaceCollaborationView) -> Result<Self, Self::Error> {
        let pair = CanonicalWorkspacePair::from_ordered(
            view.workspace_a_id().clone(),
            view.workspace_b_id().clone(),
        )?;
        let proposed_by_side = pair
            .side_of(view.proposed_by_workspace_id())
            .ok_or(WorkspaceCollaborationViewError::ProposerNotInPair)?;
        let accepted = match (
            view.accepted_by_workspace_id(),
            view.accepted_by_person_id(),
            view.accepted_at(),
        ) {
            (Some(ws), Some(person), Some(at)) => Some(CollaborationAcceptance {
                accepted_by_workspace_id: ws.clone(),
                accepted_by_person_id: person.clone(),
                accepted_at: at,
            }),
            (None, None, None) => None,
            _ => return Err(WorkspaceCollaborationViewError::IncompleteAcceptanceMetadata),
        };
        let phase = match view.state() {
            WorkspaceCollaborationState::Proposed => WorkspaceCollaborationPhase::Proposed,
            WorkspaceCollaborationState::Active => {
                let acceptance =
                    accepted.ok_or(WorkspaceCollaborationViewError::ActiveRequiresAcceptance)?;
                WorkspaceCollaborationPhase::Active {
                    accepted_by_workspace_id: acceptance.accepted_by_workspace_id,
                    accepted_by_person_id: acceptance.accepted_by_person_id,
                    accepted_at: acceptance.accepted_at,
                }
            }
            WorkspaceCollaborationState::Revoked => match (
                view.revoked_by_workspace_id(),
                view.revoked_by_person_id(),
                view.revoked_at(),
            ) {
                (Some(ws), Some(person), Some(at)) => WorkspaceCollaborationPhase::Revoked {
                    accepted,
                    revoked_by_workspace_id: ws.clone(),
                    revoked_by_person_id: person.clone(),
                    revoked_at: at,
                },
                _ => return Err(WorkspaceCollaborationViewError::RevokedRequiresRevocation),
            },
        };
        Ok(Self {
            collaboration_id: view.collaboration_id().clone(),
            pair,
            proposed_by_side,
            proposed_by_person_id: view.proposed_by_person_id().clone(),
            created_at: view.created_at(),
            updated_at: view.updated_at(),
            phase,
        })
    }
}

impl StateTag for WorkspaceCollaborationRecord {
    fn state_tag(&self) -> &'static str {
        self.state().as_str()
    }

    fn is_terminal(&self) -> bool {
        match self.phase {
            WorkspaceCollaborationPhase::Proposed | WorkspaceCollaborationPhase::Active { .. } => {
                false
            }
            WorkspaceCollaborationPhase::Revoked { .. } => true,
        }
    }
}

/// Governance events applied to an existing bilateral workspace collaboration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkspaceCollaborationEvent {
    Accept {
        caller: CollaborationCaller,
        accepting_workspace_id: WorkspaceId,
        at: Timestamp,
    },
    Revoke {
        caller: CollaborationCaller,
        revoking_workspace_id: WorkspaceId,
        at: Timestamp,
    },
}

impl EventTag for WorkspaceCollaborationEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Accept { .. } => "accept",
            Self::Revoke { .. } => "revoke",
        }
    }
}

/// Storage/notification effects emitted by a valid bilateral collaboration transition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspaceCollaborationEffect {
    RecordProposed,
    MarkActive,
    MarkRevoked,
}

/// Domain refusals specific to [`WorkspaceCollaborationMachine::transition`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkspaceCollaborationTransitionRefusal {
    PersonCallerRequired,
    WorkspaceNotInPair {
        workspace_id: WorkspaceId,
    },
    ProposerCannotSelfApprove {
        proposing_workspace_id: WorkspaceId,
    },
    CollaborationAlreadyActive {
        collaboration_id: WorkspaceCollaborationId,
    },
    CollaborationAlreadyRevoked {
        collaboration_id: WorkspaceCollaborationId,
    },
}

impl RefusalTag for WorkspaceCollaborationTransitionRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::PersonCallerRequired => "personCallerRequired",
            Self::WorkspaceNotInPair { .. } => "workspaceNotInPair",
            Self::ProposerCannotSelfApprove { .. } => "proposerCannotSelfApprove",
            Self::CollaborationAlreadyActive { .. } => "collaborationAlreadyActive",
            Self::CollaborationAlreadyRevoked { .. } => "collaborationAlreadyRevoked",
        }
    }
}

impl From<WorkspaceCollaborationTransitionRefusal> for WorkspaceCollaborationRefusal {
    fn from(refusal: WorkspaceCollaborationTransitionRefusal) -> Self {
        match refusal {
            WorkspaceCollaborationTransitionRefusal::PersonCallerRequired => {
                Self::PersonCallerRequired {}
            }
            WorkspaceCollaborationTransitionRefusal::WorkspaceNotInPair { workspace_id } => {
                Self::WorkspaceNotInPair { workspace_id }
            }
            WorkspaceCollaborationTransitionRefusal::ProposerCannotSelfApprove {
                proposing_workspace_id,
            } => Self::ProposerCannotSelfApprove {
                proposing_workspace_id,
            },
            WorkspaceCollaborationTransitionRefusal::CollaborationAlreadyActive {
                collaboration_id,
            } => Self::CollaborationAlreadyActive { collaboration_id },
            WorkspaceCollaborationTransitionRefusal::CollaborationAlreadyRevoked {
                collaboration_id,
            } => Self::CollaborationAlreadyRevoked { collaboration_id },
        }
    }
}

/// Pure `state-machine-core` governance machine for bilateral workspace collaboration.
pub struct WorkspaceCollaborationMachine;

impl WorkspaceCollaborationMachine {
    /// Apply one governance event via `<Self as StateMachine>::transition`.
    pub fn apply(
        state: &WorkspaceCollaborationRecord,
        event: WorkspaceCollaborationEvent,
    ) -> Result<
        (
            WorkspaceCollaborationRecord,
            Vec<WorkspaceCollaborationEffect>,
        ),
        WorkspaceCollaborationTransitionRefusal,
    > {
        match <Self as StateMachine>::transition(state, event) {
            Ok(outcome) => Ok(outcome),
            Err(TransitionError::Domain(refusal)) => Err(refusal),
            Err(TransitionError::NotAllowed { .. } | TransitionError::Stale) => Err(
                WorkspaceCollaborationTransitionRefusal::CollaborationAlreadyRevoked {
                    collaboration_id: state.collaboration_id.clone(),
                },
            ),
        }
    }
}

impl StateMachine for WorkspaceCollaborationMachine {
    type State = WorkspaceCollaborationRecord;
    type Event = WorkspaceCollaborationEvent;
    type Effect = WorkspaceCollaborationEffect;
    type Error = WorkspaceCollaborationTransitionRefusal;

    fn transition(
        state: &WorkspaceCollaborationRecord,
        event: WorkspaceCollaborationEvent,
    ) -> StateMachineResult<Self> {
        let (person_id, acting_workspace_id) = match &event {
            WorkspaceCollaborationEvent::Accept {
                caller,
                accepting_workspace_id,
                ..
            } => match caller {
                CollaborationCaller::Person { person_id } => {
                    (person_id.clone(), accepting_workspace_id)
                }
                CollaborationCaller::Session { .. } => {
                    return Err(TransitionError::Domain(
                        WorkspaceCollaborationTransitionRefusal::PersonCallerRequired,
                    ));
                }
            },
            WorkspaceCollaborationEvent::Revoke {
                caller,
                revoking_workspace_id,
                ..
            } => match caller {
                CollaborationCaller::Person { person_id } => {
                    (person_id.clone(), revoking_workspace_id)
                }
                CollaborationCaller::Session { .. } => {
                    return Err(TransitionError::Domain(
                        WorkspaceCollaborationTransitionRefusal::PersonCallerRequired,
                    ));
                }
            },
        };

        if !state.pair.contains(acting_workspace_id) {
            return Err(TransitionError::Domain(
                WorkspaceCollaborationTransitionRefusal::WorkspaceNotInPair {
                    workspace_id: acting_workspace_id.clone(),
                },
            ));
        }

        match (&state.phase, event) {
            (
                WorkspaceCollaborationPhase::Proposed,
                WorkspaceCollaborationEvent::Accept {
                    accepting_workspace_id,
                    at,
                    ..
                },
            ) => {
                if &accepting_workspace_id == state.proposed_by_workspace_id() {
                    return Err(TransitionError::Domain(
                        WorkspaceCollaborationTransitionRefusal::ProposerCannotSelfApprove {
                            proposing_workspace_id: accepting_workspace_id,
                        },
                    ));
                }
                let mut next = state.clone();
                next.updated_at = at;
                next.phase = WorkspaceCollaborationPhase::Active {
                    accepted_by_workspace_id: accepting_workspace_id,
                    accepted_by_person_id: person_id,
                    accepted_at: at,
                };
                Ok((next, vec![WorkspaceCollaborationEffect::MarkActive]))
            }
            (
                WorkspaceCollaborationPhase::Active { .. },
                WorkspaceCollaborationEvent::Accept { .. },
            ) => Err(TransitionError::Domain(
                WorkspaceCollaborationTransitionRefusal::CollaborationAlreadyActive {
                    collaboration_id: state.collaboration_id.clone(),
                },
            )),
            (
                WorkspaceCollaborationPhase::Revoked { .. },
                WorkspaceCollaborationEvent::Accept { .. },
            ) => Err(TransitionError::Domain(
                WorkspaceCollaborationTransitionRefusal::CollaborationAlreadyRevoked {
                    collaboration_id: state.collaboration_id.clone(),
                },
            )),
            (
                WorkspaceCollaborationPhase::Proposed,
                WorkspaceCollaborationEvent::Revoke {
                    revoking_workspace_id,
                    at,
                    ..
                },
            ) => {
                let mut next = state.clone();
                next.updated_at = at;
                next.phase = WorkspaceCollaborationPhase::Revoked {
                    accepted: None,
                    revoked_by_workspace_id: revoking_workspace_id,
                    revoked_by_person_id: person_id,
                    revoked_at: at,
                };
                Ok((next, vec![WorkspaceCollaborationEffect::MarkRevoked]))
            }
            (
                WorkspaceCollaborationPhase::Active {
                    accepted_by_workspace_id,
                    accepted_by_person_id,
                    accepted_at,
                },
                WorkspaceCollaborationEvent::Revoke {
                    revoking_workspace_id,
                    at,
                    ..
                },
            ) => {
                let mut next = state.clone();
                next.updated_at = at;
                next.phase = WorkspaceCollaborationPhase::Revoked {
                    accepted: Some(CollaborationAcceptance {
                        accepted_by_workspace_id: accepted_by_workspace_id.clone(),
                        accepted_by_person_id: accepted_by_person_id.clone(),
                        accepted_at: *accepted_at,
                    }),
                    revoked_by_workspace_id: revoking_workspace_id,
                    revoked_by_person_id: person_id,
                    revoked_at: at,
                };
                Ok((next, vec![WorkspaceCollaborationEffect::MarkRevoked]))
            }
            (
                WorkspaceCollaborationPhase::Revoked { .. },
                WorkspaceCollaborationEvent::Revoke { .. },
            ) => Err(TransitionError::Domain(
                WorkspaceCollaborationTransitionRefusal::CollaborationAlreadyRevoked {
                    collaboration_id: state.collaboration_id.clone(),
                },
            )),
        }
    }

    fn transitions() -> &'static [Transition] {
        &[
            Transition {
                from: "proposed",
                event: "accept",
                to: "active",
                terminal: false,
            },
            Transition {
                from: "proposed",
                event: "revoke",
                to: "revoked",
                terminal: true,
            },
            Transition {
                from: "active",
                event: "revoke",
                to: "revoked",
                terminal: true,
            },
        ]
    }
}

/// Pair-uniqueness proposal guard (`D1`, `0017` `UNIQUE(workspace_a_id, workspace_b_id)`).
/// Refuses duplicate proposals in either `(A, B)` or `(B, A)` direction across `Proposed`, `Active`, and `Revoked`.
pub fn propose_bilateral_collaboration<'a>(
    existing: impl IntoIterator<Item = &'a WorkspaceCollaborationRecord>,
    input: BilateralProposalInput,
) -> Result<
    (WorkspaceCollaborationRecord, WorkspaceCollaborationEffect),
    WorkspaceCollaborationRefusal,
> {
    if matches!(input.caller, CollaborationCaller::Session { .. }) {
        return Err(WorkspaceCollaborationRefusal::PersonCallerRequired {});
    }
    let pair = CanonicalWorkspacePair::new(
        input.proposing_workspace_id.clone(),
        input.peer_workspace_id.clone(),
    )
    .map_err(|error| match error {
        WorkspacePairError::SameWorkspace | WorkspacePairError::NonCanonicalOrder => {
            WorkspaceCollaborationRefusal::SameWorkspaceNotAllowed {
                workspace_id: input.proposing_workspace_id.clone(),
            }
        }
    })?;

    for record in existing {
        if record.pair() == &pair {
            return match record.state() {
                WorkspaceCollaborationState::Proposed => Err(
                    WorkspaceCollaborationRefusal::CollaborationAlreadyProposed {
                        collaboration_id: record.collaboration_id().clone(),
                    },
                ),
                WorkspaceCollaborationState::Active => {
                    Err(WorkspaceCollaborationRefusal::CollaborationAlreadyActive {
                        collaboration_id: record.collaboration_id().clone(),
                    })
                }
                WorkspaceCollaborationState::Revoked => {
                    Err(WorkspaceCollaborationRefusal::CollaborationAlreadyRevoked {
                        collaboration_id: record.collaboration_id().clone(),
                    })
                }
            };
        }
    }

    WorkspaceCollaborationRecord::propose(input)
}

#[cfg(test)]
#[path = "workspace_collaboration_machine_test.rs"]
mod tests;
