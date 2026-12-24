//! Fixed prompt-error examples shared by the harness and controller tests.
use crate::{
    DispatchAuthorization, DispatchResult, ProviderWireFailure, ProviderWireFailureKind, WorkReply,
};

#[derive(Clone, Copy)]
pub enum PromptErrorCase {
    ProviderRetired,
    ProviderTurnFailed,
}

impl PromptErrorCase {
    #[must_use]
    pub fn connection_lost(self) -> bool {
        matches!(self, Self::ProviderRetired)
    }

    #[must_use]
    pub fn expected_reply(
        self,
        authorization: DispatchAuthorization,
        correlation_id: uuid::Uuid,
    ) -> WorkReply {
        match self {
            Self::ProviderRetired => WorkReply::ConnectionLost,
            Self::ProviderTurnFailed => WorkReply::Dispatch(DispatchResult::PromptFailed {
                authorization,
                failure: ProviderWireFailure {
                    kind: ProviderWireFailureKind::Rejected,
                    code: -32603,
                    correlation_id,
                },
            }),
        }
    }
}
