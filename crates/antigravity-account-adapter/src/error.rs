use switchboard_account_contracts::{AccountProfileId, AdapterPortError, DoorEpoch};
use switchboard_credential_custody::CustodyError;
use workspace_ids::SessionRef;

/// Every refusal is typed. None of them carries secret material.
#[derive(Debug, thiserror::Error)]
pub enum AntigravityAdapterError {
    #[error("profile does not belong to the Antigravity harness")]
    WrongHarness,
    #[error("the default Antigravity home is never managed by the Router")]
    DefaultHomeProtected,
    #[error("invalid Antigravity profile directory: {reason}")]
    InvalidProfileDirectory { reason: &'static str },
    #[error("Antigravity profile directory lock busy")]
    DirectoryLockBusy,
    #[error("a personal Antigravity profile serves only its owner")]
    PersonalCrossPersonForbidden,
    #[error("credential class does not allow this operation")]
    CredentialClassMismatch,
    #[error("raw Google OAuth tokens are never extracted for proxying")]
    OAuthTokenExtractionForbidden,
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
    #[error("no eligible managed Antigravity profile")]
    NoEligibleProfile,
    #[error("Antigravity door unavailable")]
    DoorUnavailable,
    #[error("Antigravity profile filesystem operation failed")]
    Io(#[from] std::io::Error),
}

impl From<AntigravityAdapterError> for AdapterPortError {
    fn from(error: AntigravityAdapterError) -> Self {
        use AntigravityAdapterError as E;
        match error {
            E::WrongHarness
            | E::DefaultHomeProtected
            | E::PersonalCrossPersonForbidden
            | E::CredentialClassMismatch
            | E::OAuthTokenExtractionForbidden
            | E::ProjectionUnsupported => Self::NotSupported,
            E::InvalidProfileDirectory { .. }
            | E::DirectoryLockBusy
            | E::InvalidProbeOutput { .. }
            | E::MalformedUsage { .. }
            | E::InvalidTimestamp
            | E::CliUnavailable
            | E::CliTimedOut
            | E::Custody(_)
            | E::VaultSeamUnavailable
            | E::CommercialLeasePending
            | E::CommercialLeaseRefused
            | E::CommercialLeaseExpired
            | E::InvalidLeaseVariable
            | E::StaleDoorEpoch { .. }
            | E::PinnedSessionFenced { .. }
            | E::PinnedProfileMismatch { .. }
            | E::NoEligibleProfile
            | E::DoorUnavailable
            | E::Io(_) => Self::Unavailable,
        }
    }
}
