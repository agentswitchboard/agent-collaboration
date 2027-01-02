//! Project the owner's restore evidence into the result used by every caller.
use super::{
    PromptSessionLoadFailure,
    restore_failure_text::{CodedRestoreFailure, RestoreRejectionKind},
};
use collaboration_protocol::{ConversationOperationFailureKind, DeliveryCorrelationId};
use provider_session_machines::session_owner::{ProviderWireFailure, RestorePhase};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderSessionLoadOutcome {
    Ready,
    AlreadyLoaded,
    NotLoaded,
    UnsupportedLoad,
    MissingRecord,
    LiveElsewhere,
    Rejected {
        phase: RestorePhase,
        reason: ProviderSessionLoadRejection,
    },
    Unavailable {
        phase: RestorePhase,
        reason: String,
    },
    /// A close of the session won while this load was in flight: the
    /// connection dropped the restored session, and the work that asked for
    /// the load ends not sent. A later load starts a new run.
    ClosedWhileLoading {
        phase: RestorePhase,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderSessionLoadRejection {
    SessionNotFound {
        code: i64,
        correlation_id: DeliveryCorrelationId,
    },
    ProviderRejected {
        code: i64,
        correlation_id: DeliveryCorrelationId,
    },
}

impl ProviderSessionLoadRejection {
    #[must_use]
    pub fn code(&self) -> i64 {
        match self {
            Self::SessionNotFound { code, .. } | Self::ProviderRejected { code, .. } => *code,
        }
    }

    #[must_use]
    pub fn safe_detail(&self) -> String {
        match self {
            Self::SessionNotFound {
                code,
                correlation_id,
            } => RestoreRejectionKind::SessionNotFound.text(*code, correlation_id),
            Self::ProviderRejected {
                code,
                correlation_id,
            } => RestoreRejectionKind::ProviderRejected.text(*code, correlation_id),
        }
    }
}

pub fn owner_restore_outcome(
    result: provider_session_machines::session_owner::RestoreResult,
) -> ProviderSessionLoadOutcome {
    use provider_session_machines::session_owner::{
        RestoreDisposition, RestoreFailure as OwnerFailure,
    };
    let phase = result.phase;
    match result.disposition {
        RestoreDisposition::Restored { .. } => ProviderSessionLoadOutcome::Ready,
        RestoreDisposition::Retired {
            failure: OwnerFailure::Closed,
            ..
        } => ProviderSessionLoadOutcome::ClosedWhileLoading { phase },
        RestoreDisposition::Retired { failure, .. }
            if let Some(coded) = failure.coded_evidence() =>
        {
            coded_load_outcome(coded)
        }
        RestoreDisposition::Retired { failure, .. } => load_failure(phase, failure.next_step()),
    }
}
/// What a failed load means for the work that asked for it.
pub fn coded_load_outcome(failure: ProviderWireFailure) -> ProviderSessionLoadOutcome {
    if matches!(
        failure.kind,
        provider_session_machines::session_owner::ProviderWireFailureKind::Recognized {
            explanation: "live elsewhere"
        }
    ) {
        return ProviderSessionLoadOutcome::LiveElsewhere;
    }
    let phase = RestorePhase::Attempted;
    match CodedRestoreFailure::from_wire(failure) {
        CodedRestoreFailure::Rejected {
            kind,
            code,
            correlation_id,
        } => {
            let reason = match kind {
                RestoreRejectionKind::SessionNotFound => {
                    ProviderSessionLoadRejection::SessionNotFound {
                        code,
                        correlation_id,
                    }
                }
                RestoreRejectionKind::ProviderRejected => {
                    ProviderSessionLoadRejection::ProviderRejected {
                        code,
                        correlation_id,
                    }
                }
            };
            ProviderSessionLoadOutcome::Rejected { phase, reason }
        }
        CodedRestoreFailure::Unavailable(reason) => load_failure(phase, reason),
    }
}

pub fn closed_restore_reason(phase: RestorePhase) -> &'static str {
    match phase {
        RestorePhase::Preflight => {
            "This session is closed, so it cannot be restored. Reopen it if it is still needed, or start a new session."
        }
        RestorePhase::Attempted => {
            "the session closed during restore, so retry this session when ready"
        }
    }
}

pub fn load_failure(phase: RestorePhase, reason: impl Into<String>) -> ProviderSessionLoadOutcome {
    ProviderSessionLoadOutcome::Unavailable {
        phase,
        reason: reason.into(),
    }
}

pub fn load_result(outcome: ProviderSessionLoadOutcome) -> Result<(), PromptSessionLoadFailure> {
    use ConversationOperationFailureKind as Kind;
    Err(match outcome {
        ProviderSessionLoadOutcome::Ready | ProviderSessionLoadOutcome::AlreadyLoaded => {
            return Ok(());
        }
        ProviderSessionLoadOutcome::NotLoaded => failure(
            Kind::Unavailable,
            "The session could not be loaded. Try again.",
        ),
        ProviderSessionLoadOutcome::UnsupportedLoad => failure(
            Kind::UnsupportedCapability,
            "This program cannot load saved sessions. Try again with a version that supports loading.",
        ),
        ProviderSessionLoadOutcome::MissingRecord => failure(
            Kind::NotFound,
            "The Router could not find this saved session. Check the session and try again.",
        ),
        ProviderSessionLoadOutcome::LiveElsewhere => failure(
            Kind::Unavailable,
            "This session is open in another window or terminal. Close it there and try again.",
        ),
        ProviderSessionLoadOutcome::Rejected { reason, .. } => failure(
            match reason {
                ProviderSessionLoadRejection::SessionNotFound { .. } => {
                    Kind::ProviderSessionNotFound
                }
                ProviderSessionLoadRejection::ProviderRejected { .. } => Kind::Unavailable,
            },
            reason.safe_detail(),
        ),
        ProviderSessionLoadOutcome::Unavailable { reason, .. } => {
            failure(Kind::Unavailable, reason)
        }
        ProviderSessionLoadOutcome::ClosedWhileLoading { phase } => {
            failure(Kind::Unavailable, closed_restore_reason(phase))
        }
    })
}

pub fn failure(
    kind: ConversationOperationFailureKind,
    reason: impl Into<String>,
) -> PromptSessionLoadFailure {
    PromptSessionLoadFailure {
        kind,
        reason: reason.into(),
    }
}

#[cfg(test)]
#[path = "restore_outcome_test.rs"]
mod tests;
