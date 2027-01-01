use switchboard_account_contracts::{
    AccountProfileId, AdapterPortError, DoorEpoch, ProfileAdminStatus,
};
use switchboard_credential_custody::CustodyError;
use workspace_ids::SessionRef;

/// Every refusal is typed. None of them carries secret material.
#[derive(Debug, thiserror::Error)]
pub enum ClaudeAdapterError {
    #[error("profile does not belong to the Claude harness")]
    WrongHarness,
    #[error("the default Claude home is never managed by the Router")]
    DefaultHomeProtected,
    #[error("invalid Claude profile directory: {reason}")]
    InvalidProfileDirectory { reason: &'static str },
    #[error("Claude profile directory lock busy")]
    DirectoryLockBusy,
    #[error("a personal Claude profile serves only its owner")]
    CrossPersonForbidden,
    #[error("credential class does not allow this operation")]
    CredentialClassMismatch,
    #[error("malformed Claude auth status: {reason}")]
    MalformedAuthStatus { reason: &'static str },
    #[error("malformed Claude usage report: {reason}")]
    MalformedUsage { reason: &'static str },
    #[error("Claude auth status reported a different configuration directory")]
    ConfigDirectoryMismatch,
    #[error("Claude CLI unavailable")]
    CliUnavailable,
    #[error("Claude CLI probe timed out")]
    CliTimedOut,
    #[error("Claude Keychain read timed out after 5 seconds")]
    KeychainTimedOut,
    #[error("credential custody failed: {0}")]
    Custody(#[from] CustodyError),
    #[error("commercial vault seam unavailable")]
    VaultSeamUnavailable,
    #[error("commercial lease is not active yet")]
    CommercialLeasePending,
    #[error("commercial lease refused")]
    CommercialLeaseRefused,
    #[error("commercial lease expired")]
    CommercialLeaseExpired,
    #[error("commercial lease variable is invalid or protected")]
    InvalidLeaseVariable,
    #[error("Claude launches never use --bare")]
    BareFlagForbidden,
    #[error("extension projection unsupported")]
    ProjectionUnsupported,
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
    #[error("restore targets a profile other than the session's pin")]
    PinnedProfileMismatch {
        session: SessionRef,
        pinned: AccountProfileId,
        requested: AccountProfileId,
    },
    #[error("Claude door unavailable")]
    DoorUnavailable,
    #[error("the session's Claude profile is closed: {status:?}")]
    ProfileClosed { status: ProfileAdminStatus },
    #[error("no enabled managed Claude profile this person may launch")]
    NoEligibleProfile,
    #[error("Claude profile filesystem operation failed")]
    Io(#[from] std::io::Error),
}

impl From<ClaudeAdapterError> for AdapterPortError {
    fn from(error: ClaudeAdapterError) -> Self {
        use ClaudeAdapterError as E;
        match error {
            E::WrongHarness
            | E::DefaultHomeProtected
            | E::CrossPersonForbidden
            | E::CredentialClassMismatch
            | E::BareFlagForbidden
            | E::ProjectionUnsupported => Self::NotSupported,
            E::InvalidProfileDirectory { .. }
            | E::DirectoryLockBusy
            | E::MalformedAuthStatus { .. }
            | E::MalformedUsage { .. }
            | E::ConfigDirectoryMismatch
            | E::CliUnavailable
            | E::CliTimedOut
            | E::KeychainTimedOut
            | E::Custody(_)
            | E::VaultSeamUnavailable
            | E::CommercialLeasePending
            | E::CommercialLeaseRefused
            | E::CommercialLeaseExpired
            | E::InvalidLeaseVariable
            | E::StaleDoorEpoch { .. }
            | E::PinnedSessionFenced { .. }
            | E::PinnedProfileMismatch { .. }
            | E::DoorUnavailable
            | E::ProfileClosed { .. }
            | E::NoEligibleProfile
            | E::Io(_) => Self::Unavailable,
        }
    }
}
