//! The closed log names of refresh and mint failures. They carry no text that Sign-in or
//! the Keychain sent.

use super::{
    FleetCredentialError, MintErrorCode, OAuthTokenError, PersonLinkError, TokenExchangeError,
};

impl TokenExchangeError {
    pub const fn failure_kind(&self) -> &'static str {
        match self {
            Self::Unreached => "unreached",
            Self::Transport => "transport",
            Self::Refused {
                oauth_error: Some(error),
                ..
            } => match error {
                OAuthTokenError::InvalidGrant => "invalid_grant",
                OAuthTokenError::InvalidClient => "invalid_client",
                OAuthTokenError::InvalidRequest => "invalid_request",
                OAuthTokenError::InvalidDpopProof => "invalid_dpop_proof",
                OAuthTokenError::InvalidTarget => "invalid_target",
                OAuthTokenError::TemporarilyUnavailable => "temporarily_unavailable",
                OAuthTokenError::Other => "other_oauth_error",
            },
            Self::Refused {
                status,
                oauth_error: None,
            } => match status.as_u16() {
                401 => "http_401",
                429 => "http_429",
                500..=599 => "http_5xx",
                _ => "unexpected_status",
            },
            Self::InvalidResponse => "invalid_response",
            Self::Binding => "binding_mismatch",
        }
    }

    pub const fn http_status(&self) -> Option<u16> {
        match self {
            Self::Refused { status, .. } => Some(status.as_u16()),
            Self::Unreached | Self::Transport | Self::InvalidResponse | Self::Binding => None,
        }
    }
}

impl FleetCredentialError {
    pub const fn failure_kind(&self) -> &'static str {
        match self {
            Self::UnsupportedPlatform | Self::Read => "keychain_read_error",
            Self::Missing => "missing_credential",
            Self::InvalidStoredCredential => "invalid_stored_credential",
            Self::RefreshLock => "lock_io_error",
            Self::Save => "keychain_save_failed",
            Self::Changed => "keychain_changed",
            Self::SignInAgain(_) => "already_login_required",
            Self::GrantRefused => "invalid_grant",
            Self::Proof => "proof_sign_error",
            Self::Exchange(error) => error.failure_kind(),
        }
    }

    pub const fn http_status(&self) -> Option<u16> {
        match self {
            Self::GrantRefused => Some(400),
            Self::Exchange(error) => error.http_status(),
            Self::UnsupportedPlatform
            | Self::Missing
            | Self::Read
            | Self::InvalidStoredCredential
            | Self::RefreshLock
            | Self::Save
            | Self::Changed
            | Self::SignInAgain(_)
            | Self::Proof => None,
        }
    }
}

impl PersonLinkError {
    /// Names the failure of a WebSocket token request, or of the refresh it needed first.
    pub const fn failure_kind(&self) -> &'static str {
        match self {
            Self::Credential(error) => error.failure_kind(),
            Self::MintTransport => "mint_transport",
            Self::MintRefused { status, error } => match (status.as_u16(), error) {
                (401, Some(MintErrorCode::SessionRequired)) => "mint_401_session_required",
                (401, Some(MintErrorCode::ProofRefused)) => "mint_401_proof_refused",
                (401, _) => "mint_401_other",
                (403, _) => "mint_403",
                (429, _) => "mint_429",
                (500..=599, _) => "mint_5xx",
                _ => "mint_unexpected_status",
            },
            Self::InvalidMintResponse => "invalid_mint_response",
            Self::Deadline => "mint_deadline",
            // A drain closed admission, or the refresh ended without an outcome.
            Self::ConnectionState => "refresh_stopped",
            Self::HttpClient
            | Self::Upgrade
            | Self::UpgradeRefused(_)
            | Self::Socket
            | Self::Closed(_)
            | Self::Protocol
            | Self::CallEncoding
            | Self::CallRefused(_)
            | Self::ReplayRefused(_)
            | Self::WorkspaceCursor
            | Self::ApprovalCursor
            | Self::MachineCursor
            | Self::SessionCursor
            | Self::AllowanceAnswerLost
            | Self::MachineRevocationAnswerLost { .. }
            | Self::EngineRepairAnswerLost { .. }
            | Self::SessionControlAnswerLost { .. }
            | Self::AutomationAnswerLost { .. }
            | Self::WorkLogDeletionAnswerLost { .. }
            | Self::RequestId => "person_link_error",
        }
    }

    pub fn http_status(&self) -> Option<u16> {
        match self {
            Self::Credential(error) => error.http_status(),
            Self::MintRefused { status, .. } | Self::UpgradeRefused(status) => {
                Some(status.as_u16())
            }
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "failure_kind_test.rs"]
mod tests;
