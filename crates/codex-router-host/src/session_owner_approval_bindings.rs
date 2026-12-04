//! Thin session-owner hook allocating and retiring `LocalSessionBindingId`s across custody and ACP.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

use acp_client_runtime::approval_bridge::AcpApprovalCustodyAttachment;
use collaboration_protocol::SessionRef;
use router_clock::RuntimeClock;
use switchboard_approval_ports::{
    LocalSessionBindingId, SessionBindingCustodyPort, SessionOwnerApprovalValues,
};
use uuid::{ContextV7, Timestamp, Uuid};
use workspace_ids::RequestId;

/// Allocates, registers, and retires local session bindings for one provider endpoint's registry.
#[derive(Clone)]
pub(crate) struct ApprovalBindingHook {
    attachment: AcpApprovalCustodyAttachment,
    custody: Arc<dyn SessionBindingCustodyPort<ManagedAssociation = SessionRef> + Send + Sync>,
    owner_values: Arc<SessionOwnerApprovalValues>,
    clock: Arc<dyn RuntimeClock>,
    uuid_context: Arc<Mutex<ContextV7>>,
    active: Arc<Mutex<HashMap<SessionRef, LocalSessionBindingId>>>,
}

impl ApprovalBindingHook {
    #[must_use]
    pub(crate) fn new(
        attachment: AcpApprovalCustodyAttachment,
        custody: Arc<dyn SessionBindingCustodyPort<ManagedAssociation = SessionRef> + Send + Sync>,
        owner_values: Arc<SessionOwnerApprovalValues>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            attachment,
            custody,
            owner_values,
            clock,
            uuid_context: Arc::new(Mutex::new(ContextV7::new())),
            active: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Registers a fresh `LocalSessionBindingId` with custody BEFORE handing it to the ACP harness.
    pub(crate) fn bind_session(&self, target: &SessionRef) {
        let provider_session_id = String::from(target.session_id.clone());
        let binding = self.allocate_binding();
        self.custody
            .register_session_binding(binding.clone(), target.clone());
        self.attachment
            .register_local_session_binding(provider_session_id, binding.clone());
        let previous = self
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(target.clone(), binding);
        if let Some(old_binding) = previous {
            self.custody.retire_session_binding(old_binding);
        }
    }

    /// Retires the current `LocalSessionBindingId` from BOTH harness and custody.
    pub(crate) fn retire_session(&self, target: &SessionRef) {
        let provider_session_id = String::from(target.session_id.clone());
        let removed = self
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(target);
        if let Some(binding) = removed {
            self.attachment
                .retire_local_session_binding(&provider_session_id, &binding);
            self.custody.retire_session_binding(binding);
        }
    }

    fn allocate_binding(&self) -> LocalSessionBindingId {
        let now = self.clock.utc_now();
        let secs = u64::try_from(now.timestamp()).unwrap_or(0);
        let nanos = now.timestamp_subsec_nanos();
        let context = self
            .uuid_context
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let ts = Timestamp::from_unix(&*context, secs, nanos);
        let raw = Uuid::new_v7(ts).hyphenated().to_string();
        let nonce = RequestId::try_from(raw).unwrap_or_else(|_| {
            let fallback = Uuid::new_v7(Timestamp::from_unix(&*context, 0, 0))
                .hyphenated()
                .to_string();
            RequestId::try_from(fallback).unwrap_or_else(|_| fallback_request_id())
        });
        self.owner_values.allocate_session_binding(nonce)
    }
}

#[cold]
#[expect(
    clippy::expect_used,
    reason = "static fallback is a validated lowercase RFC UUIDv7 literal"
)]
fn fallback_request_id() -> RequestId {
    RequestId::try_from("01900000-0000-7000-8000-000000000000".to_owned())
        .expect("static UUIDv7 literal is valid")
}
