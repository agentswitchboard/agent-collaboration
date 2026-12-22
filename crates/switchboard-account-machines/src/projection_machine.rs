use crate::{AccountRefusal, edge, not_allowed};
use state_machine_core::{
    EventTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};

pub struct WorkspaceExtensionProjectionMachine;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtensionProjection {
    Unprojected,
    Syncing {
        target_revision: u64,
        digest: String,
    },
    Projected {
        revision: u64,
        digest: String,
    },
    DriftDetected {
        expected_revision: u64,
        expected_digest: String,
        observed_digest: String,
    },
    ProjectionFailed {
        target_revision: u64,
        expected_digest: String,
    },
}

impl StateTag for ExtensionProjection {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Unprojected => "unprojected",
            Self::Syncing { .. } => "syncing",
            Self::Projected { .. } => "projected",
            Self::DriftDetected { .. } => "drift",
            Self::ProjectionFailed { .. } => "failed",
        }
    }
    fn is_terminal(&self) -> bool {
        false
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectionEvent {
    ApplyBundle(u64, String),
    Observed { revision: u64, digest: String },
    Failed { revision: u64 },
}

impl EventTag for ProjectionEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::ApplyBundle(..) => "apply",
            Self::Observed { .. } => "observed",
            Self::Failed { .. } => "failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectionEffect {
    WriteBundle { revision: u64, digest: String },
}

impl StateMachine for WorkspaceExtensionProjectionMachine {
    type State = ExtensionProjection;
    type Event = ProjectionEvent;
    type Error = AccountRefusal;
    type Effect = ProjectionEffect;

    fn transition(state: &Self::State, event: Self::Event) -> StateMachineResult<Self> {
        use ExtensionProjection as S;
        use ProjectionEvent as E;
        let revision = match &event {
            E::ApplyBundle(rev, _)
            | E::Observed { revision: rev, .. }
            | E::Failed { revision: rev } => *rev,
        };
        let expected = match state {
            S::Unprojected => None,
            S::Syncing {
                target_revision,
                digest,
            }
            | S::Projected {
                revision: target_revision,
                digest,
            }
            | S::DriftDetected {
                expected_revision: target_revision,
                expected_digest: digest,
                ..
            }
            | S::ProjectionFailed {
                target_revision,
                expected_digest: digest,
            } => Some((*target_revision, digest)),
        };
        if let Some((current, digest)) = expected {
            if revision < current || (revision != current && !matches!(event, E::ApplyBundle(..))) {
                return Err(TransitionError::Stale);
            }
            if let E::ApplyBundle(_, requested) = &event
                && revision == current
            {
                if requested != digest {
                    return Err(TransitionError::Domain(AccountRefusal::ConflictingRevision));
                }
                if matches!(state, S::Syncing { .. } | S::Projected { .. }) {
                    return Ok((state.clone(), vec![]));
                }
            }
        }
        match (state, &event) {
            (
                S::Unprojected
                | S::Syncing { .. }
                | S::Projected { .. }
                | S::DriftDetected { .. }
                | S::ProjectionFailed { .. },
                E::ApplyBundle(_, digest),
            ) => Ok((
                S::Syncing {
                    target_revision: revision,
                    digest: digest.clone(),
                },
                vec![ProjectionEffect::WriteBundle {
                    revision,
                    digest: digest.clone(),
                }],
            )),
            (
                S::Syncing { digest, .. } | S::Projected { digest, .. },
                E::Observed {
                    digest: observed, ..
                },
            ) => {
                let next = if digest == observed {
                    S::Projected {
                        revision,
                        digest: digest.clone(),
                    }
                } else {
                    S::DriftDetected {
                        expected_revision: revision,
                        expected_digest: digest.clone(),
                        observed_digest: observed.clone(),
                    }
                };
                Ok((next, vec![]))
            }
            (S::Syncing { digest, .. }, E::Failed { .. }) => Ok((
                S::ProjectionFailed {
                    expected_digest: digest.clone(),
                    target_revision: revision,
                },
                vec![],
            )),
            (
                S::Unprojected | S::DriftDetected { .. } | S::ProjectionFailed { .. },
                E::Observed { .. } | E::Failed { .. },
            )
            | (S::Projected { .. }, E::Failed { .. }) => Err(not_allowed(state, &event)),
        }
    }

    fn transitions() -> &'static [Transition] {
        const TABLE: &[Transition] = &[
            edge("unprojected", "apply", "syncing"),
            edge("syncing", "apply", "syncing"),
            edge("projected", "apply", "projected"),
            edge("projected", "apply", "syncing"),
            edge("drift", "apply", "syncing"),
            edge("failed", "apply", "syncing"),
            edge("syncing", "failed", "failed"),
            edge("syncing", "observed", "projected"),
            edge("syncing", "observed", "drift"),
            edge("projected", "observed", "projected"),
            edge("projected", "observed", "drift"),
        ];
        TABLE
    }
}

#[cfg(test)]
#[path = "projection_machine_test.rs"]
mod tests;
