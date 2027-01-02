use central_link_protocol::LinkCallRefusal;
use reqwest::StatusCode;

mod failure_kind;

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum FleetTargetError {
    #[error("could not read the Fleet target file")]
    Read,
    #[error("invalid Fleet target JSON or organization ID")]
    InvalidDocument,
    #[error(
        "the Fleet target issuer must be an HTTPS URL without credentials, a query, or a fragment"
    )]
    InvalidIssuer,
    #[error(
        "the Fleet target needs centralAdminAudience, a canonical HTTPS centralPublicOrigin, and ownerFleetCliClientId"
    )]
    MissingFleetSettings,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum FleetCredentialError {
    #[error("Fleet credentials require the macOS login Keychain")]
    UnsupportedPlatform,
    #[error(
        "Central login missing from the Keychain. Run codex-router central login [--target <file>] (for chat admission or listing this Mac's allowed workspaces without person login, run codex-router session default-workspace show --json)."
    )]
    Missing,
    #[error("could not read the Fleet credential from the login Keychain")]
    Read,
    #[error(
        "the saved Central login cannot be read. Run codex-router central login [--target <file>] again (for chat admission or listing this Mac's allowed workspaces without person login, run codex-router session default-workspace show --json)."
    )]
    InvalidStoredCredential,
    #[error("could not open the Central login refresh lock")]
    RefreshLock,
    #[error("could not save the Central login to the Keychain")]
    Save,
    #[error(
        "the Central login changed underneath this command. Run it again to read the current item"
    )]
    Changed,
    #[error(
        "the saved Central credential may have been spent ({0}). Run codex-router central login [--target <file>] again (for chat admission or listing this Mac's allowed workspaces without person login, run codex-router session default-workspace show --json)."
    )]
    SignInAgain(RefreshUncertainty),
    /// Sign-in answered `400 invalid_grant`: the saved login is over, so it was replaced by
    /// the marker that asks for a new one.
    #[error(
        "Sign-in no longer accepts the saved Central login. Run codex-router central login [--target <file>] again (for chat admission or listing this Mac's allowed workspaces without person login, run codex-router session default-workspace show --json)."
    )]
    GrantRefused,
    #[error("could not sign the Fleet DPoP proof")]
    Proof,
    #[error(transparent)]
    Exchange(#[from] TokenExchangeError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum RefreshUncertainty {
    #[error("a prior refresh has no saved successor")]
    NoSavedSuccessor,
}

/// The OAuth `error` code of a `400` token answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OAuthTokenError {
    InvalidGrant,
    InvalidClient,
    InvalidRequest,
    InvalidDpopProof,
    InvalidTarget,
    TemporarilyUnavailable,
    Other,
}

impl OAuthTokenError {
    pub(crate) fn from_code(code: &str) -> Self {
        match code {
            "invalid_grant" => Self::InvalidGrant,
            "invalid_client" => Self::InvalidClient,
            "invalid_request" => Self::InvalidRequest,
            "invalid_dpop_proof" => Self::InvalidDpopProof,
            "invalid_target" => Self::InvalidTarget,
            "temporarily_unavailable" => Self::TemporarilyUnavailable,
            _ => Self::Other,
        }
    }
}

/// The `error` code of a `401` answer to a WebSocket token request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MintErrorCode {
    /// The login behind the access token is over.
    SessionRequired,
    ProofRefused,
    OrganizationRefused,
    Other,
}

impl MintErrorCode {
    pub(crate) fn from_code(code: &str) -> Self {
        match code {
            "session-required" => Self::SessionRequired,
            "proof-refused" => Self::ProofRefused,
            "organization-refused" => Self::OrganizationRefused,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum TokenExchangeError {
    /// No request byte left: name resolution, TCP connect or the TLS handshake failed.
    #[error(
        "the Sign-in token endpoint could not be reached; the saved Central login is unchanged"
    )]
    Unreached,
    /// The connection opened, then sending or receiving failed; the request may have arrived.
    #[error("the Sign-in token exchange failed after connecting")]
    Transport,
    #[error("Sign-in refused the Fleet token exchange with HTTP {status}")]
    Refused {
        status: StatusCode,
        /// Read from a `400` only, and absent when its body names no code.
        oauth_error: Option<OAuthTokenError>,
    },
    #[error("Sign-in returned an invalid Fleet token response")]
    InvalidResponse,
    #[error("the Fleet token does not match this organization, audience, client and proof key")]
    Binding,
}

impl TokenExchangeError {
    /// The one answer that says the saved login is over. Everything else may pass.
    pub const fn is_definite_grant_refusal(&self) -> bool {
        matches!(
            self,
            Self::Refused { status, oauth_error: Some(OAuthTokenError::InvalidGrant) }
                if status.as_u16() == 400
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum FleetLoginError {
    #[error("{0}. Check the target file and run codex-router central login again.")]
    Target(#[from] FleetTargetError),
    #[error("{}", login_credential_message(*.0))]
    Credential(#[from] FleetCredentialError),
    #[error(
        "Could not reach Sign-in. Check your connection and run codex-router central login again."
    )]
    StartTransport,
    #[error(
        "Sign-in is busy or not available at the moment (HTTP {0}). Wait a minute and run codex-router central login again."
    )]
    StartUnavailable(StatusCode),
    #[error(
        "Sign-in refused to start login (HTTP {0}). Check the target and run codex-router central login again."
    )]
    StartRefused(StatusCode),
    #[error(
        "Sign-in returned invalid device instructions. Check the target and run codex-router central login again."
    )]
    InvalidDeviceResponse,
    #[error(
        "Could not display the sign-in instructions. Run codex-router central login again in a writable terminal."
    )]
    ShowInstructions,
    #[error("You denied this sign-in. To try again, run codex-router central login.")]
    Denied,
    #[error(
        "Sign-in refused this login ({0}). The approval may have been used or rejected. Run codex-router central login again."
    )]
    Refused(&'static str),
    #[error(
        "Sign-in did not accept this Mac's proof (invalid_dpop_proof). The usual reason is a wrong clock. Turn on \"Set time and date automatically\" in System Settings, then run codex-router central login again."
    )]
    ProofRefused,
    #[error(
        "The code expired after {minutes} {unit} without approval. Run codex-router central login again for a new code.", unit = if *minutes == 1 { "minute" } else { "minutes" }
    )]
    Expired { minutes: u64 },
    #[error(
        "Sign-in did not answer until the code ended after {minutes} {unit}. If you approved it, nothing was saved here. Check your connection and run codex-router central login again.",
        unit = if *minutes == 1 { "minute" } else { "minutes" }
    )]
    UnreachableUntilExpiry { minutes: u64 },
    #[error(
        "The answer to an approved sign-in may have been lost ({0}). Run codex-router central login again for a new code."
    )]
    AnswerLost(&'static str),
    #[error(
        "Sign-in did not answer within 30 seconds. Check your connection and run codex-router central login again."
    )]
    Deadline,
}

fn login_credential_message(error: FleetCredentialError) -> String {
    match error {
        FleetCredentialError::Changed => "Another command changed the Central login. The newer login was kept. To replace it, run codex-router central login again.".to_owned(),
        FleetCredentialError::Read | FleetCredentialError::Save => format!("{error}. Unlock the Keychain and run codex-router central login again."),
        FleetCredentialError::UnsupportedPlatform => "Saving a login requires the macOS login Keychain. Run codex-router central login on a Mac.".to_owned(),
        FleetCredentialError::Missing | FleetCredentialError::InvalidStoredCredential | FleetCredentialError::SignInAgain(_) | FleetCredentialError::GrantRefused => error.to_string(),
        FleetCredentialError::RefreshLock | FleetCredentialError::Proof | FleetCredentialError::Exchange(_) => format!("{error}. Run codex-router central login again."),
    }
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum PersonLinkError {
    #[error(transparent)]
    Credential(#[from] FleetCredentialError),
    #[error("could not configure the Sign-in HTTP client")]
    HttpClient,
    #[error("could not reach the Sign-in CLI WebSocket token endpoint")]
    MintTransport,
    #[error("Sign-in refused the CLI WebSocket token with HTTP {status}")]
    MintRefused {
        status: StatusCode,
        /// Read from a `401` only, and absent when its body names no code.
        error: Option<MintErrorCode>,
    },
    #[error("Sign-in returned an invalid CLI WebSocket token response")]
    InvalidMintResponse,
    #[error("could not open the Central person WebSocket")]
    Upgrade,
    #[error("Central refused the person WebSocket with HTTP {0}")]
    UpgradeRefused(StatusCode),
    #[error("the person WebSocket closed or failed during the Central call")]
    Socket,
    #[error("the person WebSocket closed with code {0}")]
    Closed(u16),
    #[error("the person WebSocket returned an unexpected protocol frame")]
    Protocol,
    #[error("could not encode the person call")]
    CallEncoding,
    #[error("Central refused the person call ({0:?})")]
    CallRefused(LinkCallRefusal),
    #[error("refused on replay: {0:?}")]
    ReplayRefused(LinkCallRefusal),
    #[error("Central returned an invalid workspace page cursor")]
    WorkspaceCursor,
    #[error("Central returned a person approval cursor that did not advance")]
    ApprovalCursor,
    #[error("Central returned a machine page cursor that did not advance")]
    MachineCursor,
    #[error("Central returned a session page cursor that did not advance")]
    SessionCursor,
    /// The allowance change was sent and its answer never arrived. Another
    /// command mints a new operation ID, so it is a new change, not a replay.
    #[error(
        "the workspace allowance change reached Central but its answer was lost, so it may have been applied. Run codex-router central machines to see the machine's workspaces before changing it again"
    )]
    AllowanceAnswerLost,
    #[error("machine removal outcome is unknown for operation {operation_id}")]
    MachineRevocationAnswerLost {
        operation_id: workspace_ids::RequestId,
    },
    #[error("engine repair outcome is unknown for operation {operation_id}")]
    EngineRepairAnswerLost {
        operation_id: workspace_ids::RequestId,
    },
    #[error(
        "session control outcome unknown for {session_id:?}. Read the session state before changing it again"
    )]
    SessionControlAnswerLost {
        session_id: workspace_ids::CentralSessionId,
    },
    #[error("automation outcome unknown for operation {}", .operation_id.as_str())]
    AutomationAnswerLost {
        operation_id: crate::automation::OperationId,
    },
    #[error(
        "permanent text deletion outcome unknown for entry {entry_id} in workspace {workspace_id}"
    )]
    WorkLogDeletionAnswerLost {
        workspace_id: workspace_ids::WorkspaceId,
        entry_id: workspace_ids::WorkLogEntryId,
    },
    #[error("the person call reached its deadline")]
    Deadline,
    #[error("could not allocate a workspace request ID")]
    RequestId,
    #[error("the person connection could not advance")]
    ConnectionState,
}

#[cfg(test)]
#[path = "error_test.rs"]
mod tests;
