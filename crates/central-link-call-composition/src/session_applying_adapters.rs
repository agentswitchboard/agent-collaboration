//! Leaf adapters bridging Central's applying-turn ID and entropy sources into `fleet-actor-identity`.
#![forbid(unsafe_code)]

use fleet_actor_identity::{SessionSecretSource, SessionServiceError};
use fleet_identity_protocol::SessionSecret;
use fleet_runtime_ports::IdSource;
use zeroize::Zeroizing;

/// The host could not fill a session secret from secure entropy.
#[derive(Clone, Copy, Debug)]
pub struct SessionEntropyUnavailable;

pub(crate) type FillSessionSecret = fn(&mut [u8; 32]) -> Result<(), SessionEntropyUnavailable>;

pub(crate) struct ApplyingIds<'input>(pub(crate) &'input dyn IdSource);

impl central_engine_model::IdSource for ApplyingIds<'_> {
    fn next_id(&mut self) -> uuid::Uuid {
        self.0.new_id()
    }
}

pub(crate) struct ApplyingSecrets(pub(crate) FillSessionSecret);

impl SessionSecretSource for ApplyingSecrets {
    fn new_session_secret(&mut self) -> Result<SessionSecret, SessionServiceError> {
        let mut bytes = Zeroizing::new([0; 32]);
        (self.0)(&mut bytes).map_err(|_| SessionServiceError::SecretUnavailable)?;
        Ok(SessionSecret::from_bytes(&bytes))
    }
}
