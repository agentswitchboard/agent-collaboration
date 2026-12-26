use crate::PrincipalSlotId;
use std::fmt;
use zeroize::Zeroizing;

/// A machine-local comparison key. Only the opaque slot ID may leave the machine.
#[derive(Clone, PartialEq, Eq)]
pub struct LocalPrincipalDigest(Zeroizing<String>);

impl LocalPrincipalDigest {
    /// Bind only to the machine-local account database.
    pub fn as_storage_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for LocalPrincipalDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LocalPrincipalDigest([redacted])")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid local principal digest")]
pub struct InvalidPrincipalDigest;

impl TryFrom<String> for LocalPrincipalDigest {
    type Error = InvalidPrincipalDigest;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let value = Zeroizing::new(value);
        if value.trim().is_empty() || value.chars().any(char::is_control) {
            return Err(InvalidPrincipalDigest);
        }
        Ok(Self(value))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthProbeResult {
    Authenticated {
        local_digest: LocalPrincipalDigest,
        principal_slot_id: PrincipalSlotId,
        auth_mode: String,
        plan_type: Option<String>,
    },
    SignedOut,
    ReauthRequired {
        reason: String,
    },
    PrincipalMismatch {
        expected: LocalPrincipalDigest,
        observed: LocalPrincipalDigest,
    },
    Unavailable,
}
