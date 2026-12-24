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

/// Drive one target from a fresh disk observation. Each adapter supplies the
/// effect at its own home. A failed target does not short-circuit its siblings.
pub fn drive_workspace_skill_projection<E>(
    revision: u64,
    expected: &str,
    perform: impl FnOnce() -> Result<switchboard_account_contracts::ProjectionReport, E>,
) -> Result<
    switchboard_account_contracts::ProjectionReport,
    switchboard_account_contracts::AdapterPortError,
> {
    use ExtensionProjection as S;
    use WorkspaceExtensionProjectionMachine as Machine;
    use switchboard_account_contracts::{AdapterPortError, ProjectionReport, ProjectionState};
    let unavailable = AdapterPortError::Unavailable;
    let (syncing, effects) = Machine::transition(
        &S::Unprojected,
        ProjectionEvent::ApplyBundle(revision, expected.to_owned()),
    )
    .map_err(|_| unavailable)?;
    let [ProjectionEffect::WriteBundle { .. }] = effects.as_slice() else {
        return Err(unavailable);
    };
    let event = match perform() {
        Ok(report) if report.state == ProjectionState::Unprojected => return Ok(report),
        Ok(report)
            if report.revision == revision
                && matches!(
                    report.state,
                    ProjectionState::Projected | ProjectionState::DriftDetected
                ) =>
        {
            // Unsafe trees have no hash. An empty observation cannot equal
            // a validated SHA-512 target and is never exposed as a digest.
            ProjectionEvent::Observed {
                revision,
                digest: report.observed_digest.unwrap_or_default(),
            }
        }
        Ok(_) | Err(_) => ProjectionEvent::Failed { revision },
    };
    let (result, _) = Machine::transition(&syncing, event).map_err(|_| unavailable)?;
    let (state, observed_digest) = match result {
        S::Projected { digest, .. } => (ProjectionState::Projected, Some(digest)),
        S::DriftDetected {
            observed_digest, ..
        } => (
            ProjectionState::DriftDetected,
            (!observed_digest.is_empty()).then_some(observed_digest),
        ),
        S::ProjectionFailed { .. } => (ProjectionState::Failed, None),
        S::Unprojected | S::Syncing { .. } => return Err(unavailable),
    };
    Ok(ProjectionReport {
        revision,
        state,
        observed_digest,
    })
}

#[cfg(test)]
#[path = "projection_machine_test.rs"]
mod tests;
