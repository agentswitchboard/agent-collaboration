//! The native client owns credentials. Only the enrolled principal's digest and
//! display hint cross the account registry boundary.
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error("invalid Antigravity account field: {0}")]
    Invalid(&'static str),
    #[error("Antigravity account label, profile or principal already registered")]
    Duplicate,
    #[error("Antigravity account unavailable")]
    Missing,
    #[error("Antigravity reauthentication attempt no longer owns the account")]
    Conflict,
    #[error("Antigravity account storage unavailable")]
    Storage,
}

impl From<sqlx::Error> for RegistryError {
    fn from(error: sqlx::Error) -> Self {
        if error
            .as_database_error()
            .is_some_and(|e| e.is_unique_violation())
        {
            Self::Duplicate
        } else {
            Self::Storage
        }
    }
}

type Result<T> = std::result::Result<T, RegistryError>;

pub fn new_identity(now: DateTime<Utc>) -> Result<Uuid> {
    let seconds =
        u64::try_from(now.timestamp()).map_err(|_| RegistryError::Invalid("timestamp"))?;
    Ok(Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        seconds,
        now.timestamp_subsec_nanos(),
    )))
}

pub(crate) fn parse_identity(value: &str) -> Result<Uuid> {
    Uuid::parse_str(value)
        .ok()
        .filter(|id| {
            id.get_version_num() == 7
                && id.get_variant() == uuid::Variant::RFC4122
                && id.to_string() == value
        })
        .ok_or(RegistryError::Invalid("uuid"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub struct AntigravityAccountId(Uuid);
impl TryFrom<Uuid> for AntigravityAccountId {
    type Error = RegistryError;
    fn try_from(value: Uuid) -> Result<Self> {
        parse_identity(&value.to_string()).map(Self)
    }
}
impl AntigravityAccountId {
    pub(crate) fn parse(value: &str) -> Result<Self> {
        parse_identity(value).map(Self)
    }
    pub fn new(now: DateTime<Utc>) -> Result<Self> {
        new_identity(now).map(Self)
    }
    pub fn uuid(self) -> Uuid {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityAccountLabel(String);
impl AntigravityAccountLabel {
    pub fn parse(value: &str) -> Result<Self> {
        if value.is_empty()
            || value.trim() != value
            || value.chars().count() > 64
            || value.chars().any(char::is_control)
        {
            return Err(RegistryError::Invalid("label"));
        }
        Ok(Self(value.to_owned()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityProfileHome(PathBuf);
impl AntigravityProfileHome {
    pub fn parse(path: &Path) -> Result<Self> {
        if path.starts_with("/private/tmp")
            || (cfg!(target_os = "macos") && path.starts_with("/tmp"))
        {
            return Err(RegistryError::Invalid("profile_home"));
        }
        Self::from_stored(path)
    }

    // Older registrations must remain visible even when they cannot be enrolled again.
    pub(crate) fn from_stored(path: &Path) -> Result<Self> {
        let normalized: PathBuf = path.components().collect();
        if !path.is_absolute()
            || path.parent().is_none()
            || path.as_os_str() != normalized.as_os_str()
            || path
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
            || path.to_str().is_none_or(|s| s.contains('\0'))
        {
            return Err(RegistryError::Invalid("profile_home"));
        }
        Ok(Self(normalized))
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct PrincipalKey(String);

#[derive(Clone, PartialEq, Eq)]
pub struct EnrolledPrincipal {
    key: PrincipalKey,
    hint: String,
}
impl EnrolledPrincipal {
    pub(crate) fn digest(&self) -> &str {
        &self.key.0
    }
    pub(crate) fn from_stored(digest: String, hint: String) -> Result<Self> {
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err(RegistryError::Invalid("principal_key"));
        }
        if !hint
            .strip_suffix("***")
            .is_some_and(|s| s.chars().count() == 1 && s.chars().all(char::is_alphanumeric))
        {
            return Err(RegistryError::Invalid("principal_redacted"));
        }
        Ok(Self {
            key: PrincipalKey(digest),
            hint,
        })
    }
    pub fn from_status(principal: &str) -> Result<Self> {
        let normalized = principal.trim().to_lowercase();
        let initial = normalized
            .chars()
            .next()
            .filter(|c| c.is_alphanumeric())
            .ok_or(RegistryError::Invalid("principal"))?;
        if normalized
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(RegistryError::Invalid("principal"));
        }
        Ok(Self {
            key: PrincipalKey(format!("{:x}", Sha256::digest(normalized.as_bytes()))),
            hint: format!("{initial}***"),
        })
    }
    pub fn redacted(&self) -> &str {
        &self.hint
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReauthResult {
    Valid,
    PrincipalMismatch,
    NeedsSignIn,
}

impl ReauthResult {
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Self::Valid => "valid",
            Self::PrincipalMismatch => "principal_mismatch",
            Self::NeedsSignIn => "needs_sign_in",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountAuthState {
    Valid,
    Reauthenticating(Uuid),
    PrincipalMismatch,
    NeedsSignIn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthFence {
    pub state: AccountAuthState,
    pub revision: i64,
}
impl AuthFence {
    pub(crate) fn decode(state: &str, revision: i64, attempt: Option<&str>) -> Result<Self> {
        if revision < 0 {
            return Err(RegistryError::Invalid("auth_revision"));
        }
        let state = match (state, attempt) {
            ("valid", None) => AccountAuthState::Valid,
            ("reauthenticating", Some(id)) => {
                AccountAuthState::Reauthenticating(parse_identity(id)?)
            }
            ("principal_mismatch", None) => AccountAuthState::PrincipalMismatch,
            ("needs_sign_in", None) => AccountAuthState::NeedsSignIn,
            _ => return Err(RegistryError::Invalid("auth_state")),
        };
        Ok(Self { state, revision })
    }
}

#[derive(Clone)]
pub struct AntigravityAccount {
    pub account_id: AntigravityAccountId,
    pub label: AntigravityAccountLabel,
    pub profile_home: AntigravityProfileHome,
    pub principal: EnrolledPrincipal,
    pub fence: AuthFence,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[cfg(test)]
#[path = "antigravity_accounts_test.rs"]
mod tests;
