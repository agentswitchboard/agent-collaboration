//! Enrollment-row encryption with the Router's one data key.
//!
//! The v1 bytes and associated data are unchanged since the first enrolled
//! Macs: the fixed-nonce vector test pins them.

use std::fmt;

use uuid::{Uuid, Variant};
use zeroize::Zeroizing;

use crate::{data_key_custody::PooledCredentialDataKey, model::SecretStoreError, sealed_envelope};

const FORMAT_VERSION: u8 = 1;
const ASSOCIATED_DATA_DOMAIN: &[u8] = b"switchboard.enrollment-row\0";

/// The durable identity of one active enrollment row.
pub struct EnrollmentRowContext {
    machine_id: Uuid,
    organization_id: Uuid,
    enrollment_id: Uuid,
    deployment_origin: String,
    generation: u64,
}

impl EnrollmentRowContext {
    /// Builds the context from canonical IDs and the adapter's validated origin string.
    pub fn new(
        machine_id: &str,
        organization_id: &str,
        enrollment_id: &str,
        deployment_origin: &str,
        generation: u64,
    ) -> Result<Self, SecretStoreError> {
        if deployment_origin.is_empty() {
            return Err(SecretStoreError::InvalidEnrollmentRowContext);
        }
        let parse =
            |value| parse_canonical_id(value).ok_or(SecretStoreError::InvalidEnrollmentRowContext);
        Ok(Self {
            machine_id: parse(machine_id)?,
            organization_id: parse(organization_id)?,
            enrollment_id: parse(enrollment_id)?,
            deployment_origin: deployment_origin.to_owned(),
            generation,
        })
    }
}

/// A lowercase hyphenated RFC 4122 UUIDv7, exactly as written.
pub(crate) fn parse_canonical_id(value: &str) -> Option<Uuid> {
    let id = Uuid::try_parse(value).ok()?;
    (id.get_version_num() == 7
        && id.get_variant() == Variant::RFC4122
        && id.hyphenated().to_string() == value)
        .then_some(id)
}

/// The enrollment row's nonempty UTF-8 refresh credential, zeroized on drop.
pub struct EnrollmentRowCredential(Zeroizing<Vec<u8>>);

impl EnrollmentRowCredential {
    /// Copies a token directly into zeroizing storage.
    #[must_use]
    pub fn copy_from(token: &str) -> Option<Self> {
        if token.is_empty() {
            return None;
        }
        let mut bytes = Zeroizing::new(Vec::with_capacity(token.len()));
        bytes.extend_from_slice(token.as_bytes());
        Some(Self(bytes))
    }

    /// Exposes the bytes for the enrollment adapter's credential handoff.
    #[must_use]
    pub fn expose_bytes(&self) -> &[u8] {
        self.0.as_slice()
    }
}

impl fmt::Debug for EnrollmentRowCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[redacted]")
    }
}

/// Key capability restricted to sealing and opening enrollment refresh tokens.
pub struct EnrollmentRowSealer(PooledCredentialDataKey);

impl EnrollmentRowSealer {
    /// Builds the capability from a key its caller's custody loaded.
    #[must_use]
    pub fn from_key(key: PooledCredentialDataKey) -> Self {
        Self(key)
    }

    /// Seals the refresh token against its exact row identity and generation.
    pub fn seal(
        &self,
        context: &EnrollmentRowContext,
        credential: &EnrollmentRowCredential,
    ) -> Result<Vec<u8>, SecretStoreError> {
        sealed_envelope::seal(
            &self.0,
            FORMAT_VERSION,
            &associated_data(context)?,
            credential.expose_bytes(),
        )
    }

    /// Authenticates the row and opens its token into zeroizing memory.
    pub fn open(
        &self,
        context: &EnrollmentRowContext,
        sealed: &[u8],
    ) -> Result<EnrollmentRowCredential, SecretStoreError> {
        let plaintext =
            sealed_envelope::open(&self.0, FORMAT_VERSION, &associated_data(context)?, sealed)?;
        std::str::from_utf8(&plaintext).map_err(|_| SecretStoreError::InvalidCredentialEncoding)?;
        Ok(EnrollmentRowCredential(plaintext))
    }
}

/// The v1 associated data: the length-prefixed identity, then the generation
/// as eight raw big-endian bytes.
fn associated_data(context: &EnrollmentRowContext) -> Result<Vec<u8>, SecretStoreError> {
    let mut encoded = sealed_envelope::associated_data(
        ASSOCIATED_DATA_DOMAIN,
        FORMAT_VERSION,
        &[
            context.machine_id.to_string().as_str(),
            context.organization_id.to_string().as_str(),
            context.enrollment_id.to_string().as_str(),
            context.deployment_origin.as_str(),
        ],
    )?;
    encoded.extend_from_slice(&context.generation.to_be_bytes());
    Ok(encoded)
}

#[cfg(test)]
#[path = "enrollment_row_sealer_test.rs"]
mod tests;
