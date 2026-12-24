#![deny(clippy::wildcard_enum_match_arm)]
use antigravity_account_adapter::AntigravityAdapterError;
use claude_account_adapter::ClaudeAdapterError;
use codex_account_adapter::CodexAdapterError;
use switchboard_account_contracts::AdapterPortError;
use switchboard_account_controller::{
    ControllerError, PoolRequest, format_human_exhaustion_refusal,
};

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
    #[error("{0}")]
    Exhausted(String),
    #[error(transparent)]
    Grok(#[from] grok_account_adapter::GrokAdapterError),
    #[error(transparent)]
    Cursor(#[from] cursor_account_adapter::CursorAdapterError),
}

pub(crate) fn selection_refusal(
    request: &PoolRequest<'_>,
    err: ControllerError,
) -> HarnessAccountsError {
    match &err {
        ControllerError::Selection(reason) => {
            HarnessAccountsError::Exhausted(format_human_exhaustion_refusal(request.scope, reason))
        }
        ControllerError::OutsideScope
        | ControllerError::Stale
        | ControllerError::Pinned(_)
        | ControllerError::Floor(_)
        | ControllerError::Port(_) => err.into(),
    }
}
