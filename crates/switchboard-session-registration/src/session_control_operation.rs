//! Project an authenticated session-control request and its result into
//! the conversation operation contract, preserving uncertain effects.
use crate::{
    ProviderSessionRegistration, SessionCloseReopenError, SessionControlCaller,
    create_admission_policy::validation_failure,
};
use collaboration_protocol::{
    ConversationOperationFailure, ConversationOperationFailureKind as Kind,
    ConversationOperationFailureStage as Stage, OperationId, ProviderIdentity,
    ProviderOperationEffect, ProviderOperationKind, SessionRef,
};

impl SessionCloseReopenError {
    #[must_use]
    pub const fn operation_kind(self) -> Kind {
        match self {
            Self::SessionClosed => Kind::SessionClosed,
            Self::SessionArchived => Kind::SessionArchived,
            Self::NotAuthorized => Kind::NotAuthorized,
            Self::SessionEnded | Self::NoSuchSession => Kind::NotFound,
            Self::Unavailable => Kind::Unavailable,
            Self::OutcomeUnknown => Kind::OutcomeUnknown,
        }
    }
}

impl ProviderSessionRegistration {
    /// Resolve both managed records and admitted interactive credentials. The
    /// save still verifies the binding and caller against the current link.
    #[expect(
        clippy::result_large_err,
        reason = "Preserve the typed admission refusal."
    )]
    pub async fn check_session_control_target(
        &self,
        operation: &OperationId,
        target: &SessionRef,
    ) -> Result<(), ConversationOperationFailure> {
        self.session_desired_state(target)
            .await
            .and_then(|state| state.ok_or(SessionCloseReopenError::NoSuchSession))
            .map(|_| ())
            .map_err(|error| {
                let mut refusal = validation_failure(
                    error.operation_kind(),
                    &error.to_string(),
                    operation.clone(),
                );
                refusal.stage = Stage::Admission;
                refusal.target = Some(target.clone());
                refusal
            })
    }

    /// The transport must already have verified the owner socket or the
    /// bearer-bound session against the claimed identity.
    #[expect(
        clippy::result_large_err,
        reason = "Preserves the typed conversation failure required by the Host backend."
    )]
    pub async fn save_session_control(
        &self,
        operation: OperationId,
        target: &SessionRef,
        actor: &ProviderIdentity,
        kind: ProviderOperationKind,
    ) -> Result<(), ConversationOperationFailure> {
        let caller = match actor {
            ProviderIdentity::Human { .. } => SessionControlCaller::RouterOperator,
            ProviderIdentity::Session(session) => SessionControlCaller::Session(session),
        };
        let result = match kind {
            ProviderOperationKind::ConversationClose => self
                .close_registered_session(target, caller)
                .await
                .map(|_| ()),
            ProviderOperationKind::ConversationReopen => self
                .reopen_registered_session(target, caller)
                .await
                .map(|_| ()),
            ProviderOperationKind::ConversationCreate
            | ProviderOperationKind::ConversationLoad
            | ProviderOperationKind::ConversationResume
            | ProviderOperationKind::ConversationPrompt
            | ProviderOperationKind::ConversationCancel => {
                return Err(validation_failure(
                    Kind::InvalidRequest,
                    "expected close or reopen",
                    operation,
                ));
            }
        };
        result.map_err(|error| {
            let mut failure =
                validation_failure(error.operation_kind(), &error.to_string(), operation);
            failure.target = Some(target.clone());
            if error == SessionCloseReopenError::OutcomeUnknown {
                failure.stage = Stage::Settlement;
                failure.effect = ProviderOperationEffect::Unknown;
            } else {
                failure.stage = Stage::Admission;
            }
            failure
        })
    }
}
