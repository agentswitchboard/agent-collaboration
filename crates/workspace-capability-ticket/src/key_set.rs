//! Atomic ticket signing key-set validation and downgrade fence (Track 1 §1.3).

use crate::identifiers::TicketKeyId;
use crate::ticket::{ML_DSA_65_PUBLIC_KEY_BYTES, TicketAlgorithm};
use std::collections::BTreeMap;

/// Key algorithm presented in a candidate key-set entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum KeyAlgorithm {
    MlDsa65,
    Unsupported(u8),
}

/// Key purpose carried on a ticket signing key record.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum KeyPurpose {
    WorkspaceCapabilityTicket,
    Other,
}

/// Key lifecycle state (Track 1 §1.3, §5).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum KeyState {
    Staged,
    Active,
    Grace,
    Retired,
    Revoked,
}

/// Whether the public key was produced by unwrap-and-derive (§4.4) rather than
/// read unvalidated from storage or an untrusted feed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum KeyValidationStatus {
    ValidatedByUnwrapAndDerive,
    Unvalidated,
}

/// Candidate entry supplied to [`ValidatedTicketKeySet::try_new`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TicketKeyEntry {
    pub kid: TicketKeyId,
    pub algorithm: KeyAlgorithm,
    pub purpose: KeyPurpose,
    pub state: KeyState,
    pub public_key: Vec<u8>,
    pub validation: KeyValidationStatus,
}

/// Refusal when applying a candidate key set atomically (Track 1 §1.3).
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum TicketKeySetError {
    #[error("duplicate key id {kid} in ticket key set")]
    DuplicateKeyId { kid: TicketKeyId },
    #[error("key {kid} uses a non-ML-DSA-65 algorithm")]
    UnsupportedAlgorithm { kid: TicketKeyId },
    #[error("key {kid} is not validated by unwrap-and-derive")]
    UnvalidatedKey { kid: TicketKeyId },
    #[error("key {kid} public key length {actual} is not 1,952 bytes")]
    InvalidPublicKeyLength { kid: TicketKeyId, actual: usize },
}

/// A validated ML-DSA-65 public key inside a [`ValidatedTicketKeySet`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedTicketKey {
    kid: TicketKeyId,
    algorithm: TicketAlgorithm,
    purpose: KeyPurpose,
    state: KeyState,
    public_key: Box<[u8; ML_DSA_65_PUBLIC_KEY_BYTES]>,
}

impl ValidatedTicketKey {
    #[must_use]
    pub const fn kid(&self) -> TicketKeyId {
        self.kid
    }

    #[must_use]
    pub const fn algorithm(&self) -> TicketAlgorithm {
        self.algorithm
    }

    #[must_use]
    pub const fn purpose(&self) -> KeyPurpose {
        self.purpose
    }

    #[must_use]
    pub const fn state(&self) -> KeyState {
        self.state
    }

    #[must_use]
    pub fn public_key(&self) -> &[u8; ML_DSA_65_PUBLIC_KEY_BYTES] {
        &self.public_key
    }

    /// Track 1 §1.3 downgrade fence:
    /// `key.alg == ticket.alg && key.purpose == WorkspaceCapabilityTicket && key.state ∈ {Staged, Active, Grace}`.
    #[must_use]
    pub const fn is_usable_for_ticket(&self, ticket_algorithm: TicketAlgorithm) -> bool {
        matches!(
            (self.algorithm, ticket_algorithm),
            (TicketAlgorithm::MlDsa65, TicketAlgorithm::MlDsa65)
        ) && matches!(self.purpose, KeyPurpose::WorkspaceCapabilityTicket)
            && matches!(
                self.state,
                KeyState::Staged | KeyState::Active | KeyState::Grace
            )
    }
}

/// Atomically validated key set at a specific `key_set_generation` (`central_revocation_log.seq`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedTicketKeySet {
    key_set_generation: u64,
    keys: BTreeMap<TicketKeyId, ValidatedTicketKey>,
}

impl ValidatedTicketKeySet {
    /// Atomically validates every entry. A duplicate `kid`, any non-ML-DSA-65
    /// entry, any unvalidated key, or any wrong-length public key rejects the
    /// whole set and produces no partial state.
    pub fn try_new(
        key_set_generation: u64,
        entries: impl IntoIterator<Item = TicketKeyEntry>,
    ) -> Result<Self, TicketKeySetError> {
        let mut keys = BTreeMap::new();
        for entry in entries {
            let algorithm = match entry.algorithm {
                KeyAlgorithm::MlDsa65 => TicketAlgorithm::MlDsa65,
                KeyAlgorithm::Unsupported(_) => {
                    return Err(TicketKeySetError::UnsupportedAlgorithm { kid: entry.kid });
                }
            };
            if entry.validation != KeyValidationStatus::ValidatedByUnwrapAndDerive {
                return Err(TicketKeySetError::UnvalidatedKey { kid: entry.kid });
            }
            let actual = entry.public_key.len();
            let public_key: Box<[u8; ML_DSA_65_PUBLIC_KEY_BYTES]> = entry
                .public_key
                .into_boxed_slice()
                .try_into()
                .map_err(|_| TicketKeySetError::InvalidPublicKeyLength {
                    kid: entry.kid,
                    actual,
                })?;
            let validated = ValidatedTicketKey {
                kid: entry.kid,
                algorithm,
                purpose: entry.purpose,
                state: entry.state,
                public_key,
            };
            if keys.insert(entry.kid, validated).is_some() {
                return Err(TicketKeySetError::DuplicateKeyId { kid: entry.kid });
            }
        }
        Ok(Self {
            key_set_generation,
            keys,
        })
    }

    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.key_set_generation
    }

    #[must_use]
    pub fn get(&self, kid: TicketKeyId) -> Option<&ValidatedTicketKey> {
        self.keys.get(&kid)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &ValidatedTicketKey> {
        self.keys.values()
    }
}

#[cfg(test)]
#[path = "key_set_test.rs"]
mod tests;
