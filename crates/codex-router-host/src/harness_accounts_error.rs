#![deny(clippy::wildcard_enum_match_arm)]
use antigravity_account_adapter::AntigravityAdapterError;
use claude_account_adapter::ClaudeAdapterError;
use codex_account_adapter::CodexAdapterError;
use switchboard_account_contracts::{AccountHarnessKind, AdapterPortError, ProfileAdminStatus};
use switchboard_account_controller::{ControllerError, PoolRequest, format_selection_refusal};

#[derive(Debug, thiserror::Error)]
pub enum HarnessAccountsError {
    #[error(transparent)]
    Controller(#[from] ControllerError),
    #[error(transparent)]
    Composition(#[from] std::io::Error),
    #[error(transparent)]
    Adapter(#[from] CodexAdapterError),
    #[error(transparent)]
    ClaudeAdapter(#[from] ClaudeAdapterError),
    #[error(transparent)]
    AntigravityAdapter(#[from] AntigravityAdapterError),
    #[error(transparent)]
    Port(#[from] AdapterPortError),
    #[error("{message}")]
    SelectionRefused {
        reason: Box<switchboard_account_controller::SelectionError>,
        message: String,
    },
    #[error("the session is pinned to another {} account", .harness.display_name())]
    PinnedElsewhere { harness: AccountHarnessKind },
    #[error("the session's {} account is closed: {status:?}", .harness.display_name())]
    AccountClosed {
        harness: AccountHarnessKind,
        status: ProfileAdminStatus,
    },
    #[error(transparent)]
    Grok(#[from] grok_account_adapter::GrokAdapterError),
    #[error(transparent)]
    Cursor(#[from] cursor_account_adapter::CursorAdapterError),
}

pub(crate) fn selection_refusal(
    request: &PoolRequest<'_>,
    err: ControllerError,
) -> HarnessAccountsError {
    match err {
        ControllerError::Selection(reason) => HarnessAccountsError::SelectionRefused {
            message: format_selection_refusal(request.scope, &reason, request.limit_id),
            reason: Box::new(reason),
        },
        ControllerError::OutsideScope
        | ControllerError::Stale
        | ControllerError::Pinned(_)
        | ControllerError::Floor(_)
        | ControllerError::Port(_) => err.into(),
    }
}
