//! A pending promotion owns the lease until Central gives a definite answer.
#![deny(clippy::wildcard_enum_match_arm)]
use crate::ProviderOperationStoreError as Error;
use crate::side_session_records::{LeaseLifetime, SideCommand, StoredSideSession};
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use workspace_ids::RequestId;

pub(super) struct SideSessionMachine;

#[derive(Clone, Debug)]
pub(crate) enum SideLifecycleEvent {
    FollowStarted {
        now_ms: i64,
    },
    FollowEnded {
        now_ms: i64,
        ttl_ms: i64,
    },
    RestartAnchored {
        now_ms: i64,
        ttl_ms: i64,
    },
    ExpireDue {
        now_ms: i64,
    },
    ParentArchived,
    BeginKeep {
        request_id: RequestId,
        now_ms: i64,
    },
    KeepPromoted,
    KeepRejected {
        followed: bool,
        now_ms: i64,
        ttl_ms: i64,
    },
    DisposeRequested,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum SideLifecycleRefusal {
    KeepInProgress,
    AlreadyDisposed,
    Kept,
    InvalidDeadline,
}
impl RefusalTag for SideLifecycleRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::KeepInProgress => "keepInProgress",
            Self::AlreadyDisposed => "alreadyDisposed",
            Self::Kept => "kept",
            Self::InvalidDeadline => "invalidDeadline",
        }
    }
}
impl EventTag for SideLifecycleEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::FollowStarted { .. } => "start",
            Self::FollowEnded { .. } => "end",
            Self::RestartAnchored { .. } => "restart",
            Self::ExpireDue { .. } => "expire",
            Self::ParentArchived => "archive",
            Self::BeginKeep { .. } => "begin",
            Self::KeepPromoted => "promoted",
            Self::KeepRejected { .. } => "rejected",
            Self::DisposeRequested => "dispose",
        }
    }
}
impl StateTag for LeaseLifetime {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Followed => "followed",
            Self::Unfollowed { .. } => "unfollowed",
            Self::Keeping(_) => "keeping",
            Self::Kept => "kept",
            Self::Disposed => "disposed",
        }
    }
    fn is_terminal(&self) -> bool {
        matches!(self, Self::Kept | Self::Disposed)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum SideLifecycleEffect {
    Persist,
}

impl StateMachine for SideSessionMachine {
    type State = LeaseLifetime;
    type Event = SideLifecycleEvent;
    type Effect = SideLifecycleEffect;
    type Error = SideLifecycleRefusal;

    fn transition(state: &Self::State, event: Self::Event) -> StateMachineResult<Self> {
        use LeaseLifetime::{Disposed, Followed, Keeping, Kept, Unfollowed};
        use SideLifecycleEvent::{
            BeginKeep, DisposeRequested, ExpireDue, FollowEnded, FollowStarted, KeepPromoted,
            KeepRejected, ParentArchived, RestartAnchored,
        };
        use SideLifecycleRefusal as Refusal;
        use TransitionError::Domain;
        let invalid = TransitionError::NotAllowed {
            state: state.state_tag(),
            event: event.event_tag(),
        };
        let next = match state {
            Kept => return Err(Domain(Refusal::Kept)),
            Disposed => return Err(Domain(Refusal::AlreadyDisposed)),
            Keeping(_) => match event {
                DisposeRequested => return Err(Domain(Refusal::KeepInProgress)),
                ExpireDue { .. } | ParentArchived | BeginKeep { .. } => state.clone(),
                KeepPromoted => Kept,
                KeepRejected { followed: true, .. } => Followed,
                KeepRejected {
                    followed: false,
                    now_ms,
                    ttl_ms,
                } => unfollowed(now_ms, ttl_ms)?,
                FollowStarted { .. } | FollowEnded { .. } | RestartAnchored { .. } => {
                    return Err(invalid);
                }
            },
            Followed => match event {
                ExpireDue { .. } => Followed,
                FollowEnded { now_ms, ttl_ms } | RestartAnchored { now_ms, ttl_ms } => {
                    unfollowed(now_ms, ttl_ms)?
                }
                DisposeRequested | ParentArchived => Disposed,
                BeginKeep { request_id, .. } => Keeping(request_id),
                FollowStarted { .. } | KeepPromoted | KeepRejected { .. } => return Err(invalid),
            },
            Unfollowed { expires_ms, .. } => match event {
                FollowStarted { now_ms } | BeginKeep { now_ms, .. } if now_ms >= *expires_ms => {
                    return Err(Domain(Refusal::AlreadyDisposed));
                }
                FollowStarted { .. } => Followed,
                BeginKeep { request_id, .. } => Keeping(request_id),
                ExpireDue { now_ms } if now_ms < *expires_ms => state.clone(),
                ExpireDue { .. } | DisposeRequested | ParentArchived => Disposed,
                FollowEnded { .. }
                | RestartAnchored { .. }
                | KeepPromoted
                | KeepRejected { .. } => return Err(invalid),
            },
        };
        let effects = if next == *state {
            Vec::new()
        } else {
            vec![SideLifecycleEffect::Persist]
        };
        Ok((next, effects))
    }

    fn transitions() -> &'static [Transition] {
        &[
            Transition {
                from: "followed",
                event: "end",
                to: "unfollowed",
                terminal: false,
            },
            Transition {
                from: "followed",
                event: "restart",
                to: "unfollowed",
                terminal: false,
            },
            Transition {
                from: "followed",
                event: "expire",
                to: "followed",
                terminal: false,
            },
            Transition {
                from: "followed",
                event: "archive",
                to: "disposed",
                terminal: true,
            },
            Transition {
                from: "followed",
                event: "begin",
                to: "keeping",
                terminal: false,
            },
            Transition {
                from: "followed",
                event: "dispose",
                to: "disposed",
                terminal: true,
            },
            Transition {
                from: "unfollowed",
                event: "start",
                to: "followed",
                terminal: false,
            },
            Transition {
                from: "unfollowed",
                event: "expire",
                to: "disposed",
                terminal: true,
            },
            Transition {
                from: "unfollowed",
                event: "expire",
                to: "unfollowed",
                terminal: false,
            },
            Transition {
                from: "unfollowed",
                event: "archive",
                to: "disposed",
                terminal: true,
            },
            Transition {
                from: "unfollowed",
                event: "begin",
                to: "keeping",
                terminal: false,
            },
            Transition {
                from: "unfollowed",
                event: "dispose",
                to: "disposed",
                terminal: true,
            },
            Transition {
                from: "keeping",
                event: "begin",
                to: "keeping",
                terminal: false,
            },
            Transition {
                from: "keeping",
                event: "expire",
                to: "keeping",
                terminal: false,
            },
            Transition {
                from: "keeping",
                event: "archive",
                to: "keeping",
                terminal: false,
            },
            Transition {
                from: "keeping",
                event: "promoted",
                to: "kept",
                terminal: true,
            },
            Transition {
                from: "keeping",
                event: "rejected",
                to: "followed",
                terminal: false,
            },
            Transition {
                from: "keeping",
                event: "rejected",
                to: "unfollowed",
                terminal: false,
            },
        ]
    }
}

fn unfollowed(
    now_ms: i64,
    ttl_ms: i64,
) -> Result<LeaseLifetime, TransitionError<SideLifecycleRefusal>> {
    let expires_ms = now_ms
        .checked_add(ttl_ms)
        .filter(|_| now_ms >= 0 && ttl_ms > 0)
        .ok_or(TransitionError::Domain(
            SideLifecycleRefusal::InvalidDeadline,
        ))?;
    Ok(LeaseLifetime::Unfollowed {
        since_ms: now_ms,
        expires_ms,
    })
}

impl LeaseLifetime {
    pub(crate) fn advance(&self, event: SideLifecycleEvent) -> Result<Self, Error> {
        SideSessionMachine::transition(self, event)
            .map(|(next, _)| next)
            .map_err(|_| Error::TransitionConflict)
    }
    pub(crate) fn active_times(&self) -> Result<(Option<i64>, Option<i64>), Error> {
        match self {
            Self::Followed => Ok((None, None)),
            Self::Unfollowed {
                since_ms,
                expires_ms,
            } => Ok((Some(*since_ms), Some(*expires_ms))),
            Self::Keeping(_) | Self::Disposed | Self::Kept => Err(Error::TransitionConflict),
        }
    }
}

impl StoredSideSession {
    /// Decide only after the caller has checked the owner, lease and request receipt.
    pub fn command(
        &self,
        keep: bool,
        request: &RequestId,
        now_ms: i64,
    ) -> Result<SideCommand, Error> {
        use SideLifecycleRefusal as Refusal;
        let event = if keep {
            SideLifecycleEvent::BeginKeep {
                request_id: request.clone(),
                now_ms,
            }
        } else {
            SideLifecycleEvent::DisposeRequested
        };
        match SideSessionMachine::transition(&self.lifetime, event) {
            Ok((LeaseLifetime::Keeping(_), effects)) => Ok(SideCommand::Promote {
                fresh: !effects.is_empty(),
            }),
            Ok((LeaseLifetime::Disposed, _)) => Ok(SideCommand::Dispose),
            Err(TransitionError::Domain(Refusal::AlreadyDisposed)) => {
                Ok(SideCommand::AlreadyDisposed)
            }
            Err(TransitionError::Domain(Refusal::Kept)) => Ok(SideCommand::AlreadyKept),
            Err(TransitionError::Domain(Refusal::KeepInProgress)) => {
                Ok(SideCommand::KeepInProgress)
            }
            Ok((
                LeaseLifetime::Followed | LeaseLifetime::Unfollowed { .. } | LeaseLifetime::Kept,
                _,
            ))
            | Err(
                TransitionError::Domain(Refusal::InvalidDeadline)
                | TransitionError::NotAllowed { .. }
                | TransitionError::Stale,
            ) => Err(Error::TransitionConflict),
        }
    }
}
#[cfg(test)]
#[path = "side_session_machine_test.rs"]
mod tests;
