use switchboard_account_contracts::{
    AccountProfileId, AdapterPortError, DoorEpoch, SessionFenceError,
};
use workspace_ids::SessionRef;

#[derive(Debug, thiserror::Error)]
pub enum CodexAdapterError {
    #[error(transparent)]
    Busy(#[from] switchboard_account_contracts::BusyAccounts),
    #[error("profile owner does not match requester")]
    OwnerMismatch,
    #[error("authentication method does not match the Codex profile")]
    UnsupportedAuthMethod,
    #[error(
        "Codex login outcome unknown for profile {profile_id:?}, check the profile before retrying"
    )]
    LoginOutcomeUnknown { profile_id: AccountProfileId },
    #[error("socket path has {length} bytes, maximum {limit}")]
    SocketPathTooLong { length: usize, limit: usize },
    #[error("invalid profile directory: {reason}")]
    InvalidProfileDirectory { reason: &'static str },
    #[error("invalid Codex profile configuration")]
    InvalidConfig,
    #[error("workspace skill sync failed")]
    WorkspaceSyncFailed,
    /// The Codex server of this account runs, and would keep its old login.
    #[error(
        "this account is in use on this Mac. Sign in through Switchboard, which waits for its running work"
    )]
    ServerRuns,
    #[error("profile directory is locked")]
    DirectoryLockBusy,
    #[error("authentication token injection refused")]
    ForbiddenAuthTokenInjection,
    #[error("invalid account protocol: {reason}")]
    ProtocolViolation { reason: &'static str },
    #[error("account transport unavailable")]
    TransportUnavailable,
    #[error("account request timed out")]
    RequestTimedOut,
    #[error("authentication adoption failed: {reason}")]
    AdoptionFailed { reason: &'static str },
    #[error("stale door epoch: expected {expected:?}, observed {observed:?}")]
    StaleDoorEpoch {
        expected: DoorEpoch,
        observed: DoorEpoch,
    },
    #[error("pinned session fenced")]
    PinnedSessionFenced {
        profile_id: AccountProfileId,
        session: SessionRef,
    },
    #[error("account filesystem operation failed")]
    Io(#[from] std::io::Error),
}

impl From<CodexAdapterError> for AdapterPortError {
    fn from(error: CodexAdapterError) -> Self {
        use CodexAdapterError as E;
        match error {
            E::Busy(reason) => Self::Busy(reason),
            E::DirectoryLockBusy => Self::Unavailable,
            E::OwnerMismatch | E::UnsupportedAuthMethod | E::ForbiddenAuthTokenInjection => {
                Self::NotSupported
            }
            E::LoginOutcomeUnknown { .. }
            | E::SocketPathTooLong { .. }
            | E::InvalidProfileDirectory { .. }
            | E::InvalidConfig
            | E::WorkspaceSyncFailed
            | E::ServerRuns
            | E::ProtocolViolation { .. }
            | E::TransportUnavailable
            | E::RequestTimedOut
            | E::AdoptionFailed { .. }
            | E::StaleDoorEpoch { .. }
            | E::PinnedSessionFenced { .. }
            | E::Io(_) => Self::Unavailable,
        }
    }
}

impl From<CodexAdapterError> for SessionFenceError {
    fn from(error: CodexAdapterError) -> Self {
        use CodexAdapterError as E;
        match error {
            E::StaleDoorEpoch { .. } => Self::StaleEpoch,
            E::PinnedSessionFenced { .. } => Self::Fenced,
            E::Busy(_)
            | E::OwnerMismatch
            | E::UnsupportedAuthMethod
            | E::LoginOutcomeUnknown { .. }
            | E::SocketPathTooLong { .. }
            | E::InvalidProfileDirectory { .. }
            | E::InvalidConfig
            | E::WorkspaceSyncFailed
            | E::ServerRuns
            | E::DirectoryLockBusy
            | E::ForbiddenAuthTokenInjection
            | E::ProtocolViolation { .. }
            | E::TransportUnavailable
            | E::RequestTimedOut
            | E::AdoptionFailed { .. }
            | E::Io(_) => Self::Unavailable,
        }
    }
}
