//! In-memory mirror of locally registered provider sessions for synchronous approval lookup.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

use collaboration_protocol::SessionRef;
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationState,
};
use workspace_ids::CentralSessionId;

/// In-memory mirror of locally registered provider sessions, updated synchronously on every
/// durable store commit and seeded on startup reconciliation.
#[derive(Clone, Default)]
pub(super) struct LocalApprovalRecordCache(
    Arc<Mutex<HashMap<SessionRef, (ProviderRegistrationAttachment, CentralSessionId)>>>,
);

impl LocalApprovalRecordCache {
    pub(super) fn record_registered(
        &self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        central_session_id: &CentralSessionId,
    ) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                target.clone(),
                (attachment.clone(), central_session_id.clone()),
            );
    }

    pub(super) fn remove(&self, target: &SessionRef) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(target);
    }

    pub(super) fn seed_from_rows(&self, rows: &[(SessionRef, ProviderRegistrationState)]) {
        let mut map = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        map.clear();
        for (target, state) in rows {
            if let ProviderRegistrationState::Registered {
                attachment,
                binding,
            } = state
            {
                map.insert(
                    target.clone(),
                    (attachment.clone(), binding.central_session_id.clone()),
                );
            }
        }
    }

    pub(super) fn lookup(
        &self,
        target: &SessionRef,
    ) -> Option<(ProviderRegistrationAttachment, CentralSessionId)> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(target)
            .cloned()
    }
}
