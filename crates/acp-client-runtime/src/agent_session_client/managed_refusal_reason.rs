//! Maps an ACP custody fallthrough to the true `ManagedInteractionRefusal` reason.

use session_event_model::managed_interaction_refusal::ManagedInteractionRefusal;

#[derive(Clone, Copy, Debug)]
pub(super) enum CustodyFallthrough {
    NoApprovalCustody,
    NoPromptTurn,
    SessionUnbound,
}

impl CustodyFallthrough {
    pub(super) const fn code(self) -> &'static str {
        match self {
            Self::NoApprovalCustody => "no_approval_custody",
            Self::NoPromptTurn => "no_prompt_turn",
            Self::SessionUnbound => "session_unbound",
        }
    }
}

pub(super) const fn refine_managed_refusal(
    policy_refusal: ManagedInteractionRefusal,
    fallthrough: Option<CustodyFallthrough>,
) -> ManagedInteractionRefusal {
    match fallthrough {
        Some(CustodyFallthrough::NoPromptTurn) => {
            ManagedInteractionRefusal::NoActiveTurnForApproval
        }
        Some(CustodyFallthrough::SessionUnbound) => {
            ManagedInteractionRefusal::SessionNotRegisteredForApprovals
        }
        Some(CustodyFallthrough::NoApprovalCustody) | None => policy_refusal,
    }
}
