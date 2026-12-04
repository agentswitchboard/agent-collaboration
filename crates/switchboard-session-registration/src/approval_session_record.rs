//! Synchronous Mac-local `CentralSessionId` lookup for approval custody (zero network I/O).

use std::sync::{OnceLock, Weak};

use collaboration_protocol::SessionRef;
use switchboard_approval_custody::ApprovalSessionRecordPort;
use switchboard_message_system::CentralWorkNextMove;
use workspace_ids::CentralSessionId;

use super::{ProviderSessionRegistration, RegistrationFailure, attachment_uses_link};

/// Host-installed weak handle to `ProviderSessionRegistration` implementing `ApprovalSessionRecordPort`.
#[derive(Clone, Default)]
pub struct ApprovalSessionRecord(Weak<OnceLock<ProviderSessionRegistration>>);

impl ApprovalSessionRecord {
    #[must_use]
    pub fn new(registrar: Weak<OnceLock<ProviderSessionRegistration>>) -> Self {
        Self(registrar)
    }
}

impl ApprovalSessionRecordPort for ApprovalSessionRecord {
    type ManagedAssociation = SessionRef;

    fn central_session_id(
        &self,
        association: &Self::ManagedAssociation,
    ) -> Option<CentralSessionId> {
        let slot = self.0.upgrade()?;
        let registrar = slot.get()?;
        registrar.central_session_id(association)
    }
}

impl ApprovalSessionRecordPort for ProviderSessionRegistration {
    type ManagedAssociation = SessionRef;

    fn central_session_id(
        &self,
        association: &Self::ManagedAssociation,
    ) -> Option<CentralSessionId> {
        let (attachment, central_session_id) = self.local_records.lookup(association)?;
        match self.registered_link() {
            Ok(link) => attachment_uses_link(&attachment, &link).then_some(central_session_id),
            Err(refusal) => match refusal.valid_move() {
                // While the link is reconnecting, keep the local session binding visible so
                // approval custody holds the ask until RunGate enters Ready rather than refusing.
                CentralWorkNextMove::Wait => Some(central_session_id),
                CentralWorkNextMove::EnrollThisMac
                | CentralWorkNextMove::EnrollThisMacAgain
                | CentralWorkNextMove::NoneForThisRun => None,
            },
        }
    }
}

impl ProviderSessionRegistration {
    /// Refreshes the synchronous local approval-record cache from `ProviderOperationStore`.
    pub async fn refresh_local_approval_records(&self) -> Result<(), RegistrationFailure> {
        let rows = self
            .store
            .lock()
            .await
            .unsettled_provider_registrations()
            .await
            .map_err(|_| RegistrationFailure::Store)?;
        self.local_records.seed_from_rows(&rows);
        Ok(())
    }
}

#[cfg(test)]
#[path = "approval_session_record_test.rs"]
mod tests;
