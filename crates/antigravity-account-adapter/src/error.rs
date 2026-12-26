use switchboard_account_contracts::{
    AccountProfileId, AdapterPortError, DoorEpoch, SessionFenceError,
};
use switchboard_credential_custody::CustodyError;
use workspace_ids::SessionRef;

/// Every refusal is typed. None of them carries secret material.
#[derive(Debug, thiserror::Error)]
pub enum AntigravityAdapterError {
    #[error(transparent)]
    Busy(#[from] switchboard_account_contracts::BusyAccounts),
    #[error("profile does not belong to the Antigravity harness")]
    WrongHarness,
    #[error("the default Antigravity home is never managed by the Router")]
    GeminiDirectoryOverlap,
    #[error("invalid Antigravity profile directory: {reason}")]
    InvalidProfileDirectory { reason: &'static str },
    #[error("profile directory is locked")]
    DirectoryLockBusy,
    #[error("the Antigravity profile belongs to another person")]
    OwnerMismatch,
    #[error("the profile's auth method does not allow this operation")]
    AuthMethodMismatch,
    #[error("the Antigravity profile has no sealed Gemini API key")]
    MissingApiKey,
    #[error("unrecognised agy probe output: {reason}")]
    InvalidProbeOutput { reason: &'static str },
    #[error("malformed agy usage report: {reason}")]
    MalformedUsage { reason: &'static str },
    #[error("invalid RFC 3339 timestamp")]
    InvalidTimestamp,
    #[error("agy CLI unavailable")]
    CliUnavailable,
    #[error("agy CLI probe timed out")]
    CliTimedOut,
    #[error("credential custody failed: {0}")]
    Custody(#[from] CustodyError),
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
    #[error("no eligible managed Antigravity profile")]
    NoEligibleProfile,
    #[error("Antigravity door unavailable")]
    DoorUnavailable,
    #[error("Antigravity workspace skill sync failed: {0}")]
    WorkspaceSync(#[from] switchboard_workspace_extensions::skill_projection::SkillProjectionError),
    #[error("Antigravity profile filesystem operation failed")]
    Io(#[from] std::io::Error),
}

impl From<AntigravityAdapterError> for SessionFenceError {
    fn from(error: AntigravityAdapterError) -> Self {
        use AntigravityAdapterError as E;
        match error {
            E::StaleDoorEpoch { .. } => Self::StaleEpoch,
            E::PinnedSessionFenced { .. } | E::PinnedProfileMismatch { .. } => Self::Fenced,
            E::Busy(_)
            | E::WrongHarness
            | E::GeminiDirectoryOverlap
            | E::InvalidProfileDirectory { .. }
            | E::DirectoryLockBusy
            | E::OwnerMismatch
            | E::AuthMethodMismatch
            | E::MissingApiKey
            | E::InvalidProbeOutput { .. }
            | E::MalformedUsage { .. }
            | E::InvalidTimestamp
            | E::CliUnavailable
            | E::CliTimedOut
            | E::Custody(_)
            | E::NoEligibleProfile
            | E::DoorUnavailable
            | E::WorkspaceSync(_)
            | E::Io(_) => Self::Unavailable,
        }
    }
}

impl From<AntigravityAdapterError> for AdapterPortError {
    fn from(error: AntigravityAdapterError) -> Self {
        use AntigravityAdapterError as E;
        match error {
            E::Busy(reason) => Self::Busy(reason),
            E::DirectoryLockBusy => Self::Unavailable,
            E::WrongHarness
            | E::GeminiDirectoryOverlap
            | E::OwnerMismatch
            | E::AuthMethodMismatch => Self::NotSupported,
            E::InvalidProfileDirectory { .. }
            | E::InvalidProbeOutput { .. }
            | E::MalformedUsage { .. }
            | E::InvalidTimestamp
            | E::CliUnavailable
            | E::CliTimedOut
            | E::Custody(_)
            | E::MissingApiKey
            | E::StaleDoorEpoch { .. }
            | E::PinnedSessionFenced { .. }
            | E::PinnedProfileMismatch { .. }
            | E::NoEligibleProfile
            | E::DoorUnavailable
            | E::WorkspaceSync(_)
            | E::Io(_) => Self::Unavailable,
        }
    }
}
