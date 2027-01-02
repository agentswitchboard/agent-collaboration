//! Immediate refusal responses for Router-managed provider interactions.

use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManagedInteractionRefusal {
    /// Codex managed turns: approvals are held by owner decision initiative/D212.
    ApprovalsUnavailableOnBuild,
    /// This session has no approval custody attached.
    SessionWithoutApprovals,
    /// Approval custody is attached, but this session is not registered for approvals.
    SessionNotRegisteredForApprovals,
    /// Approval custody is attached, but the ask arrived without an active prompt turn.
    NoActiveTurnForApproval,
}

impl ManagedInteractionRefusal {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::ApprovalsUnavailableOnBuild => "approvalsUnavailableOnBuild",
            Self::SessionWithoutApprovals => "sessionWithoutApprovals",
            Self::SessionNotRegisteredForApprovals => "sessionNotRegisteredForApprovals",
            Self::NoActiveTurnForApproval => "noActiveTurnForApproval",
        }
    }

    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::ApprovalsUnavailableOnBuild => "approvals are not available on this build",
            Self::SessionWithoutApprovals => "approvals are not active for this session",
            Self::SessionNotRegisteredForApprovals => {
                "this session is not registered for approvals"
            }
            Self::NoActiveTurnForApproval => {
                "approval request arrived without an active prompt turn"
            }
        }
    }

    #[must_use]
    pub fn acp_permission(self) -> Value {
        json!({"outcome":{"outcome":"cancelled"}})
    }

    #[must_use]
    pub fn acp_form(self) -> Value {
        json!({"action":"cancel"})
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExternalProviderApprovalRefusalReason {
    MissingPromptContext,
    ApprovalBrokerUnavailable,
    Managed { refusal: ManagedInteractionRefusal },
}

impl ExternalProviderApprovalRefusalReason {
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::MissingPromptContext => "missingPromptContext",
            Self::ApprovalBrokerUnavailable => "approvalBrokerUnavailable",
            Self::Managed { refusal } => refusal.code(),
        }
    }

    #[must_use]
    pub const fn message(&self) -> &'static str {
        match self {
            Self::Managed { refusal } => refusal.reason(),
            reason => reason.code(),
        }
    }
}
