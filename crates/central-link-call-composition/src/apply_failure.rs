use central_engine_model::TransitionError;
use central_link_protocol::{
    CentralCallReply, MachineLinkCloseCode, keep_warm_rpc::KeepWarmReplyMismatch,
};
use central_storage::StoreFailure;
use fleet_actor_identity::{SessionMachineRefusal, SessionServiceError};
use fleet_identity_protocol::SessionReplyMismatch;

/// An applying callback rejects its transaction on every failure.
#[derive(Debug)]
pub enum SessionApplyFailure {
    Store(StoreFailure),
    EntropyUnavailable,
    Wiring(SessionWiringFault),
    Terminal(SessionApplyFault),
    SessionProofNotAccepted,
}

#[derive(Debug, thiserror::Error)]
pub enum OrganizationLoanFailure {
    #[error(transparent)]
    Store(#[from] StoreFailure),
    #[error(transparent)]
    Wiring(#[from] SessionWiringFault),
}

#[derive(Debug, thiserror::Error)]
pub enum SessionWiringFault {
    #[error("session transaction owner has no provisioned organization stamp")]
    UnprovisionedStore,
    #[error("session transaction owner belongs to a different organization")]
    ForeignOrganizationStore,
}

#[derive(Debug)]
pub enum SessionApplyFault {
    SessionTimeOutOfRange,
    InvalidSessionId,
    SessionMachine(TransitionError<SessionMachineRefusal>),
    ApplyingClockOutOfRange,
    CheckedReply(SessionReplyMismatch),
    KeepWarmReply(KeepWarmReplyMismatch),
    InconsistentEnrollment,
}

/// These outcomes may leave a transaction successfully. Wire faults are projected afterwards.
/// The reply is boxed: a link reply is far larger than a lapse.
#[derive(Debug)]
pub enum SessionApplySuccess {
    Answered(Box<CentralCallReply>),
    AuthorityLapsed(MachineLinkCloseCode),
}

pub type SessionApplyResult = Result<SessionApplySuccess, SessionApplyFailure>;

impl From<OrganizationLoanFailure> for SessionApplyFailure {
    fn from(failure: OrganizationLoanFailure) -> Self {
        match failure {
            OrganizationLoanFailure::Store(failure) => Self::Store(failure),
            OrganizationLoanFailure::Wiring(fault) => Self::Wiring(fault),
        }
    }
}

impl From<KeepWarmReplyMismatch> for SessionApplyFailure {
    fn from(mismatch: KeepWarmReplyMismatch) -> Self {
        Self::Terminal(SessionApplyFault::KeepWarmReply(mismatch))
    }
}

impl From<StoreFailure> for SessionApplyFailure {
    fn from(failure: StoreFailure) -> Self {
        Self::Store(failure)
    }
}

impl From<SessionReplyMismatch> for SessionApplyFailure {
    fn from(failure: SessionReplyMismatch) -> Self {
        Self::Terminal(SessionApplyFault::CheckedReply(failure))
    }
}

impl From<SessionServiceError> for SessionApplyFailure {
    fn from(failure: SessionServiceError) -> Self {
        match failure {
            SessionServiceError::Store(failure) => Self::Store(failure),
            SessionServiceError::SecretUnavailable => Self::EntropyUnavailable,
            SessionServiceError::TimeOutOfRange => {
                Self::Terminal(SessionApplyFault::SessionTimeOutOfRange)
            }
            SessionServiceError::InvalidSessionId => {
                Self::Terminal(SessionApplyFault::InvalidSessionId)
            }
            SessionServiceError::Machine(failure) => {
                Self::Terminal(SessionApplyFault::SessionMachine(failure))
            }
        }
    }
}

/// Test-only: Registered is answered by Register only after the session
/// write, so failing it here rolls that write back.
#[cfg(feature = "test-support")]
pub fn inject_registered_reply_fault(
    armed: &std::sync::atomic::AtomicBool,
    result: SessionApplyResult,
) -> SessionApplyResult {
    use fleet_identity_protocol::RegisterFleetSessionReply;
    use std::sync::atomic::Ordering;
    if matches!(&result,
        Ok(SessionApplySuccess::Answered(reply))
        if matches!(&**reply, CentralCallReply::RegisterFleetSession(envelope)
            if matches!(envelope.body, RegisterFleetSessionReply::Registered { .. }))
    ) && armed.swap(false, Ordering::AcqRel)
    {
        return Err(SessionReplyMismatch::CreatorAnswerForOperator.into());
    }
    result
}
