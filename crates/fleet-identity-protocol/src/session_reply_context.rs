//! Check the parts of a session reply that the originating request determines.
//! A reply that fails its check is not an answer to that request.

use crate::{
    EndFleetSession, EndFleetSessionReply, EndSessionTarget, EndedSessionCause,
    PresentedSessionSecret, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode,
    RegisterSessionRefusal, SessionCreator, SessionKind, SessionSettlement,
};
use workspace_ids::{CentralSessionId, SessionId, SessionRef};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SessionReplyMismatch {
    #[error("session control reply names a different session")]
    ControlOtherSession,
    #[error("the eligibility reply does not match this start")]
    StartBinding,
    #[error("the session reply names a different agent session than the request")]
    AgentSessionMismatch,
    #[error("only a session creator can receive a creator answer")]
    CreatorAnswerForOperator,
    #[error("NoSecret must correspond to a session creator presenting Nothing")]
    SecretPresentation,
    #[error("only a delegate register can receive ParentNotValid")]
    ParentForOrdinarySession,
    #[error("only an ordinary register naming no workspace can receive WorkspaceRequired")]
    WorkspaceRequiredUnexpected,
    #[error("a cross-workspace refusal requires a session or grant naming a workspace")]
    CrossWorkspaceUnexpected,
    #[error("only an admission-approval register can be refused for its approval")]
    AdmissionApprovalUnexpected,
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
    CentralGrant,
    AdmissionApproval,
}

/// The facts needed to check a register answer, without keeping the secret.
#[derive(Debug, Clone)]
pub struct RegisterReplyContext {
    agent_session_id: SessionId,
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
            SessionCreator::CentralGrant { .. } => RegisterCaller::CentralGrant,
            SessionCreator::SessionAdmissionApproval { .. } => RegisterCaller::AdmissionApproval,
        };
        Self {
            agent_session_id: request.agent_session_id.clone(),
            caller,
            delegate: matches!(request.session_kind, SessionKind::Delegate { .. }),
            names_workspace: request.workspace_id.is_some(),
            mode: match request.mode {
                RegisterMode::Initial {} | RegisterMode::Ephemeral { recovery: false } => {
                    RegisterModeKind::Initial
                }
                RegisterMode::CrashRecovery {} | RegisterMode::Ephemeral { recovery: true } => {
                    RegisterModeKind::CrashRecovery
                }
            },
        }
    }

    /// Whether the request was a crash-recovery register.
    #[must_use]
    pub fn recovers_after_crash(&self) -> bool {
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
            Reply::Registered { address, .. } if address.session_id != self.agent_session_id => {
                Err(SessionReplyMismatch::AgentSessionMismatch)
            }
            Reply::NoSuchSession {} | Reply::SessionEnded {} | Reply::WrongSecret {}
                if matches!(
                    self.caller,
                    RegisterCaller::Operator | RegisterCaller::AdmissionApproval
                ) =>
            {
                Err(SessionReplyMismatch::CreatorAnswerForOperator)
            }
            Reply::Refused {
                reason: RegisterSessionRefusal::AdmissionApprovalNotUsable {},
            } if !matches!(self.caller, RegisterCaller::AdmissionApproval) => {
                Err(SessionReplyMismatch::AdmissionApprovalUnexpected)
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
                reason: RegisterSessionRefusal::CrossWorkspaceDelegateDenied {},
            } if !self.names_workspace
                || !matches!(
                    self.caller,
                    RegisterCaller::SessionWithSecret | RegisterCaller::CentralGrant
                ) =>
            {
                Err(SessionReplyMismatch::CrossWorkspaceUnexpected)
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
        address: SessionRef,
        settlement: SessionSettlement,
    },
    AlreadySettled {
        central_session_id: CentralSessionId,
        address: SessionRef,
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
                address,
                settlement,
            } => EndFleetSessionReply::Settled {
                central_session_id,
                address,
                settlement,
            },
            Self::AlreadySettled {
                central_session_id,
                address,
                settlement,
            } => EndFleetSessionReply::AlreadySettled {
                central_session_id,
                address,
                settlement,
            },
            Self::NoSuchSession => EndFleetSessionReply::NoSuchSession {},
        }
    }
}

#[derive(Debug, Clone)]
pub struct EndReplyContext {
    target: EndSessionTarget,
    cause: EndedSessionCause,
}

impl EndReplyContext {
    #[must_use]
    pub fn from_request(request: &EndFleetSession) -> Self {
        Self {
            target: request.target.clone(),
            cause: request.cause.clone().into(),
        }
    }

    pub fn check(
        self,
        reply: EndFleetSessionReply,
    ) -> Result<EndSessionOutcome, SessionReplyMismatch> {
        let check_address = |answered: &CentralSessionId, address: &SessionRef| match &self.target {
            EndSessionTarget::CentralId { session_id, .. } if session_id != answered => {
                Err(SessionReplyMismatch::EndedOtherSession)
            }
            EndSessionTarget::Address { agent_session_id }
                if agent_session_id != &address.session_id =>
            {
                Err(SessionReplyMismatch::AgentSessionMismatch)
            }
            _ => Ok(()),
        };
        match reply {
            EndFleetSessionReply::Settled {
                central_session_id,
                address,
                settlement,
            } => {
                check_address(&central_session_id, &address)?;
                let SessionSettlement::Ended { cause, .. } = &settlement;
                if cause != &self.cause {
                    return Err(SessionReplyMismatch::EndedCause);
                }
                Ok(EndSessionOutcome::Settled {
                    central_session_id,
                    address,
                    settlement,
                })
            }
            EndFleetSessionReply::AlreadySettled {
                central_session_id,
                address,
                settlement,
            } => {
                check_address(&central_session_id, &address)?;
                Ok(EndSessionOutcome::AlreadySettled {
                    central_session_id,
                    address,
                    settlement,
                })
            }
            EndFleetSessionReply::NoSuchSession {} => Ok(EndSessionOutcome::NoSuchSession),
        }
    }
}
