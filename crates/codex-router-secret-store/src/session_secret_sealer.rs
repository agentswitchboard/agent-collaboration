//! Sealing of a registered session's central secret with the Router's one data
//! key, bound to that exact session row.
//!
//! A session only exists under an enrollment whose row was sealed with this
//! key, so the sealer loads it with `MustExist` and never provisions one: a
//! missing key is `KeyMissing`, and an unreadable secret ends the session at
//! central and on the Mac rather than registering it again.

use std::fmt;

use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::{
    data_key_custody::{DataKeyCreation, DataKeyCustody, PooledCredentialDataKey},
    enrollment_row_sealer::parse_canonical_id,
    model::SecretStoreError,
    sealed_envelope,
};

const FORMAT_VERSION: u8 = 1;
const ASSOCIATED_DATA_DOMAIN: &[u8] = b"switchboard.session-secret\0";

/// The row a session secret belongs to: the machine, the enrollment it was
/// registered under, the agent's own session id and central's session id.
pub struct SessionSecretContext {
    machine_id: Uuid,
    enrollment_id: Uuid,
    agent_session_id: String,
    central_session_id: Uuid,
}

impl SessionSecretContext {
    /// Builds the context from canonical UUIDv7 ids and the agent's nonempty session id.
    pub fn new(
        machine_id: &str,
        enrollment_id: &str,
        agent_session_id: &str,
        central_session_id: &str,
    ) -> Result<Self, SecretStoreError> {
        let parse =
            |value| parse_canonical_id(value).ok_or(SecretStoreError::InvalidSessionSecretContext);
        if agent_session_id.is_empty() {
            return Err(SecretStoreError::InvalidSessionSecretContext);
        }
        Ok(Self {
            machine_id: parse(machine_id)?,
            enrollment_id: parse(enrollment_id)?,
            agent_session_id: agent_session_id.to_owned(),
            central_session_id: parse(central_session_id)?,
        })
    }

    fn associated_data(&self) -> Result<Vec<u8>, SecretStoreError> {
        sealed_envelope::associated_data(
            ASSOCIATED_DATA_DOMAIN,
            FORMAT_VERSION,
            &[
                self.machine_id.to_string().as_str(),
                self.enrollment_id.to_string().as_str(),
                self.agent_session_id.as_str(),
                self.central_session_id.to_string().as_str(),
            ],
        )
    }
}

/// A session's nonempty central secret, zeroized on drop.
pub struct SessionSecret(Zeroizing<String>);

impl SessionSecret {
    /// Copies the secret directly into zeroizing storage.
    #[must_use]
    pub fn copy_from(secret: &str) -> Option<Self> {
        (!secret.is_empty()).then(|| Self(Zeroizing::new(secret.to_owned())))
    }

    /// The secret as text, for presenting it to central.
    #[must_use]
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SessionSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[redacted]")
    }
}

/// Key capability restricted to sealing and opening session secrets.
pub struct SessionSecretSealer(PooledCredentialDataKey);

impl SessionSecretSealer {
    /// Loads the existing data key. It never creates one: with no key this is
    /// `KeyMissing`.
    pub async fn load(custody: &impl DataKeyCustody) -> Result<Self, SecretStoreError> {
        custody.load(DataKeyCreation::MustExist).await.map(Self)
    }

    /// Seals the secret against its exact session row.
    pub fn seal(
        &self,
        context: &SessionSecretContext,
        secret: &SessionSecret,
    ) -> Result<Vec<u8>, SecretStoreError> {
        sealed_envelope::seal(
            &self.0,
            FORMAT_VERSION,
            &context.associated_data()?,
            secret.expose_secret().as_bytes(),
        )
    }

    /// Authenticates the row and opens its secret into zeroizing memory.
    pub fn open(
        &self,
        context: &SessionSecretContext,
        sealed: &[u8],
    ) -> Result<SessionSecret, SecretStoreError> {
        let mut plaintext =
            sealed_envelope::open(&self.0, FORMAT_VERSION, &context.associated_data()?, sealed)?;
        match String::from_utf8(std::mem::take(&mut *plaintext)) {
            Ok(secret) if !secret.is_empty() => Ok(SessionSecret(Zeroizing::new(secret))),
            Ok(_) => Err(SecretStoreError::InvalidCredentialEnvelope),
            Err(error) => {
                error.into_bytes().zeroize();
                Err(SecretStoreError::InvalidCredentialEncoding)
            }
        }
    }
}

#[cfg(test)]
#[path = "session_secret_sealer_test.rs"]
mod tests;
