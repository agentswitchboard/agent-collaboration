//! A fixture's live machine link without a socket: the push registry holds the machine's
//! connection exactly as a welcomed socket would, until the handle is dropped.
use crate::TokioWorkspaceHost;
use crate::machine_push_registry::MachinePushRegistration;
use collaboration_central_core::ValidatedMachineConnection;

/// The registered link; dropping it disconnects the machine.
pub struct FixtureMachineLink {
    _registration: MachinePushRegistration,
}

impl FixtureMachineLink {
    /// Registers `connection` as the machine's live link on `host`, as a welcomed socket
    /// registers it.
    #[must_use]
    pub fn hold(host: &TokioWorkspaceHost, connection: &ValidatedMachineConnection) -> Self {
        Self {
            _registration: host.push_registry.register(connection),
        }
    }
}
