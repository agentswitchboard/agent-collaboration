use switchboard_account_contracts::{
    AccountProfileId, AdapterPortError, DoorEpoch, ProfileAdminStatus, SessionFenceError,
};
use switchboard_credential_custody::CustodyError;
use workspace_ids::SessionRef;

/// Every refusal is typed. None of them carries secret material.
#[derive(Debug, thiserror::Error)]
pub enum ClaudeAdapterError {
    #[error(transparent)]
    Busy(#[from] switchboard_account_contracts::BusyAccounts),
    #[error("profile does not belong to the Claude harness")]
    WrongHarness,
    #[error("the default Claude home is never managed by the Router")]
    DefaultHomeProtected,
    #[error("invalid Claude profile directory: {reason}")]
    InvalidProfileDirectory { reason: &'static str },
    #[error("profile directory is locked")]
    DirectoryLockBusy,
    #[error("a Claude profile serves only its owner")]
    OwnerMismatch,
    #[error("operation does not match Claude profile auth method")]
    AuthMethodMismatch,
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
    #[error("Claude plan limits do not apply to this sign-in")]
    LimitsNotApplicable,
    #[error("credential custody failed: {0}")]
    Custody(#[from] CustodyError),
    #[error("Claude profile has no sealed credential")]
    MissingCredential,
    #[error("Claude launches never use --bare")]
    BareFlagForbidden,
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
            E::Busy(reason) => Self::Busy(reason),
            E::DirectoryLockBusy => Self::Unavailable,
            E::LimitsNotApplicable
            | E::WrongHarness
            | E::DefaultHomeProtected
            | E::OwnerMismatch
            | E::AuthMethodMismatch
            | E::BareFlagForbidden => Self::NotSupported,
            E::InvalidProfileDirectory { .. }
            | E::MalformedAuthStatus { .. }
            | E::MalformedUsage { .. }
            | E::ConfigDirectoryMismatch
            | E::CliUnavailable
            | E::CliTimedOut
            | E::Custody(_)
            | E::MissingCredential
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

impl From<ClaudeAdapterError> for SessionFenceError {
    fn from(error: ClaudeAdapterError) -> Self {
        use ClaudeAdapterError as E;
        match error {
            E::StaleDoorEpoch { .. } => Self::StaleEpoch,
            E::PinnedSessionFenced { .. } | E::PinnedProfileMismatch { .. } => Self::Fenced,
            E::Busy(_)
            | E::LimitsNotApplicable
            | E::WrongHarness
            | E::DefaultHomeProtected
            | E::InvalidProfileDirectory { .. }
            | E::DirectoryLockBusy
            | E::OwnerMismatch
            | E::AuthMethodMismatch
            | E::MalformedAuthStatus { .. }
            | E::MalformedUsage { .. }
            | E::ConfigDirectoryMismatch
            | E::CliUnavailable
            | E::CliTimedOut
            | E::Custody(_)
            | E::MissingCredential
            | E::BareFlagForbidden
            | E::DoorUnavailable
            | E::ProfileClosed { .. }
            | E::NoEligibleProfile
            | E::Io(_) => Self::Unavailable,
        }
    }
}
