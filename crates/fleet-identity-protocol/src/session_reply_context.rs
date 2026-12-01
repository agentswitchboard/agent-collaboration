//! Check the parts of a session reply that the originating request determines.
//! A reply that fails its check is not an answer to that request.

use crate::{
    EndFleetSession, EndFleetSessionReply, EndSessionTarget, EndedSessionCause,
    PresentedSessionSecret, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode,
    RegisterSessionRefusal, SessionCreator, SessionKind, SessionSettlement,
};
use workspace_ids::CentralSessionId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SessionReplyMismatch {
    #[error("only a session creator can receive a creator answer")]
    CreatorAnswerForOperator,
    #[error("NoSecret must correspond to a session creator presenting Nothing")]
    SecretPresentation,
    #[error("only a delegate register can receive ParentNotValid")]
    ParentForOrdinarySession,
    #[error("only an ordinary register naming no workspace can receive WorkspaceRequired")]
    WorkspaceRequiredUnexpected,
    #[error("only a delegate naming its own workspace can need a collaboration")]
    CollaborationUnexpected,
    #[error("the end answer names a different central session than the request")]
    EndedOtherSession,
    #[error("the new settlement must carry the request's cause")]
    EndedCause,
}

/// A Register reply checked against its creator, kind and workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedRegisterReply(RegisterFleetSessionReply);

impl CheckedRegisterReply {
    #[must_use]
    pub fn into_wire(self) -> RegisterFleetSessionReply {
        self.0
    }
}

#[derive(Debug, Clone, Copy)]
enum RegisterCaller {
    Operator,
    SessionWithSecret,
    SessionWithoutSecret,
}

/// The facts needed to check a register answer, without keeping the secret.
#[derive(Debug, Clone, Copy)]
pub struct RegisterReplyContext {
    caller: RegisterCaller,
    delegate: bool,
    names_workspace: bool,
    mode: RegisterModeKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegisterModeKind {
    Initial,
    CrashRecovery,
}

impl RegisterReplyContext {
    #[must_use]
    pub fn from_request(request: &RegisterFleetSession) -> Self {
        let caller = match &request.creator {
            SessionCreator::RouterOperator {} => RegisterCaller::Operator,
            SessionCreator::Session { presented, .. } => match presented {
                PresentedSessionSecret::Secret { .. } => RegisterCaller::SessionWithSecret,
                PresentedSessionSecret::Nothing {} => RegisterCaller::SessionWithoutSecret,
            },
        };
        Self {
            caller,
            delegate: matches!(request.session_kind, SessionKind::Delegate { .. }),
            names_workspace: request.workspace_id.is_some(),
            mode: match request.mode {
                RegisterMode::Initial {} => RegisterModeKind::Initial,
                RegisterMode::CrashRecovery {} => RegisterModeKind::CrashRecovery,
            },
        }
    }

    /// Whether the request was a crash-recovery register.
    #[must_use]
    pub fn recovers_after_crash(self) -> bool {
        self.mode == RegisterModeKind::CrashRecovery
    }

    pub fn check(
        self,
        reply: RegisterFleetSessionReply,
    ) -> Result<CheckedRegisterReply, SessionReplyMismatch> {
        use RegisterFleetSessionReply as Reply;
        let no_secret = matches!(reply, Reply::NoSecret {});
        if no_secret != matches!(self.caller, RegisterCaller::SessionWithoutSecret) {
            return Err(SessionReplyMismatch::SecretPresentation);
        }
        match &reply {
            Reply::NoSuchSession {} | Reply::SessionEnded {} | Reply::WrongSecret {}
                if matches!(self.caller, RegisterCaller::Operator) =>
            {
                Err(SessionReplyMismatch::CreatorAnswerForOperator)
            }
            Reply::Refused {
                reason: RegisterSessionRefusal::ParentNotValid {},
            } if !self.delegate => Err(SessionReplyMismatch::ParentForOrdinarySession),
            Reply::Refused {
                reason: RegisterSessionRefusal::WorkspaceRequired {},
            } if self.delegate || self.names_workspace => {
                Err(SessionReplyMismatch::WorkspaceRequiredUnexpected)
            }
            Reply::Refused {
                reason: RegisterSessionRefusal::WorkspaceCollaborationRequired {},
            } if !self.delegate || !self.names_workspace => {
                Err(SessionReplyMismatch::CollaborationUnexpected)
            }
            Reply::Registered { .. }
            | Reply::AlreadyRegistered {}
            | Reply::AddressEnded {}
            | Reply::Refused { .. }
            | Reply::NoSecret {}
            | Reply::NoSuchSession {}
            | Reply::SessionEnded {}
            | Reply::WrongSecret {} => Ok(CheckedRegisterReply(reply)),
        }
    }
}

/// The verified outcome of an End.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndSessionOutcome {
    /// This end settled the session with the request's cause.
    Settled {
        central_session_id: CentralSessionId,
        settlement: SessionSettlement,
    },
    AlreadySettled {
        central_session_id: CentralSessionId,
        settlement: SessionSettlement,
    },
    /// Central holds no session for the target.
    NoSuchSession,
}

impl EndSessionOutcome {
    #[must_use]
    pub fn into_wire(self) -> EndFleetSessionReply {
        match self {
            Self::Settled {
                central_session_id,
                settlement,
            } => EndFleetSessionReply::Settled {
                central_session_id,
                settlement,
            },
            Self::AlreadySettled {
                central_session_id,
                settlement,
            } => EndFleetSessionReply::AlreadySettled {
                central_session_id,
                settlement,
            },
            Self::NoSuchSession => EndFleetSessionReply::NoSuchSession {},
        }
    }
}

#[derive(Debug, Clone)]
pub struct EndReplyContext {
    named: Option<CentralSessionId>,
    cause: EndedSessionCause,
}

impl EndReplyContext {
    #[must_use]
    pub fn from_request(request: &EndFleetSession) -> Self {
        Self {
            named: match &request.target {
                EndSessionTarget::CentralId { session_id } => Some(session_id.clone()),
                EndSessionTarget::Address { .. } => None,
            },
            cause: request.cause.clone().into(),
        }
    }

    pub fn check(
        self,
        reply: EndFleetSessionReply,
    ) -> Result<EndSessionOutcome, SessionReplyMismatch> {
        let named_other = |answered: &CentralSessionId| {
            self.named.as_ref().is_some_and(|named| named != answered)
        };
        match reply {
            EndFleetSessionReply::Settled {
                central_session_id,
                settlement,
            } => {
                if named_other(&central_session_id) {
                    return Err(SessionReplyMismatch::EndedOtherSession);
                }
                let SessionSettlement::Ended { cause, .. } = &settlement;
                if cause != &self.cause {
                    return Err(SessionReplyMismatch::EndedCause);
                }
                Ok(EndSessionOutcome::Settled {
                    central_session_id,
                    settlement,
                })
            }
            EndFleetSessionReply::AlreadySettled {
                central_session_id,
                settlement,
            } => {
                if named_other(&central_session_id) {
                    return Err(SessionReplyMismatch::EndedOtherSession);
                }
                Ok(EndSessionOutcome::AlreadySettled {
                    central_session_id,
                    settlement,
                })
            }
            EndFleetSessionReply::NoSuchSession {} => Ok(EndSessionOutcome::NoSuchSession),
        }
    }
}
