use switchboard_account_contracts::{AccountProfileId, AdapterPortError, DoorEpoch};
use workspace_ids::SessionRef;

#[derive(Debug, thiserror::Error)]
pub enum CodexAdapterError {
    #[error("Switchboard requires the personal profile owner")]
    PersonalCrossPersonForbidden,
    #[error("Switchboard requires an isolated Codex profile")]
    DefaultHomeProtected,
    #[error("Switchboard commercial vault is unavailable")]
    HeldVaultSeamUnavailable,
    #[error("Switchboard requires an active commercial lease")]
    CommercialLeaseInactive,
    #[error("Switchboard commercial lease expired")]
    CommercialLeaseExpired,
    #[error("Switchboard refused the commercial credential delivery")]
    InvalidCommercialDelivery,
    #[error("socket path has {length} bytes, maximum {limit}")]
    SocketPathTooLong { length: usize, limit: usize },
    #[error("invalid profile directory: {reason}")]
    InvalidProfileDirectory { reason: &'static str },
    #[error("default home cannot be removed")]
    DefaultHomeRemovalForbidden,
    #[error("explicit default home confirmation required")]
    DefaultHomeConfirmationRequired,
    #[error("host lock held")]
    HostLockHeld,
    #[error("directory lock busy")]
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
            E::PersonalCrossPersonForbidden
            | E::DefaultHomeProtected
            | E::ForbiddenAuthTokenInjection
            | E::DefaultHomeRemovalForbidden => Self::NotSupported,
            E::HeldVaultSeamUnavailable
            | E::CommercialLeaseExpired
            | E::CommercialLeaseInactive
            | E::InvalidCommercialDelivery
            | E::SocketPathTooLong { .. }
            | E::InvalidProfileDirectory { .. }
            | E::DefaultHomeConfirmationRequired
            | E::HostLockHeld
            | E::DirectoryLockBusy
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
