//! Session-owner approval binding registry allocating and retiring `LocalSessionBindingId`s.

use std::{
    collections::HashMap,
    hash::Hash,
    sync::{Arc, Mutex, PoisonError},
};

use router_clock::RuntimeClock;
use switchboard_approval_ports::{
    LocalSessionBindingId, SessionBindingCustodyPort, SessionOwnerApprovalValues,
};
use uuid::{ContextV7, Timestamp, Uuid};
use workspace_ids::RequestId;

type RegisterHarnessFn = Arc<dyn Fn(String, LocalSessionBindingId) + Send + Sync>;
type RetireHarnessFn = Arc<dyn Fn(&str, &LocalSessionBindingId) + Send + Sync>;

/// Allocates, registers, replaces, and retires `LocalSessionBindingId`s across approval custody
/// and a harness-side session-binding callback surface for one provider endpoint.
pub struct SessionOwnerApprovalBindings<Association> {
    custody: Arc<dyn SessionBindingCustodyPort<ManagedAssociation = Association> + Send + Sync>,
    owner_values: Arc<SessionOwnerApprovalValues>,
    clock: Arc<dyn RuntimeClock>,
    uuid_context: Arc<Mutex<ContextV7>>,
    active: Arc<Mutex<HashMap<Association, LocalSessionBindingId>>>,
    register_harness: RegisterHarnessFn,
    retire_harness: RetireHarnessFn,
}

impl<Association> Clone for SessionOwnerApprovalBindings<Association> {
    fn clone(&self) -> Self {
        Self {
            custody: Arc::clone(&self.custody),
            owner_values: Arc::clone(&self.owner_values),
            clock: Arc::clone(&self.clock),
            uuid_context: Arc::clone(&self.uuid_context),
            active: Arc::clone(&self.active),
            register_harness: Arc::clone(&self.register_harness),
            retire_harness: Arc::clone(&self.retire_harness),
        }
    }
}

impl<Association> SessionOwnerApprovalBindings<Association>
where
    Association: Clone + Eq + Hash + Send + Sync + 'static,
{
    #[must_use]
    pub fn new(
        custody: Arc<dyn SessionBindingCustodyPort<ManagedAssociation = Association> + Send + Sync>,
        owner_values: Arc<SessionOwnerApprovalValues>,
        clock: Arc<dyn RuntimeClock>,
        register_harness: impl Fn(String, LocalSessionBindingId) + Send + Sync + 'static,
        retire_harness: impl Fn(&str, &LocalSessionBindingId) + Send + Sync + 'static,
    ) -> Self {
        Self {
            custody,
            owner_values,
            clock,
            uuid_context: Arc::new(Mutex::new(ContextV7::new())),
            active: Arc::new(Mutex::new(HashMap::new())),
            register_harness: Arc::new(register_harness),
            retire_harness: Arc::new(retire_harness),
        }
    }

    /// Registers a fresh `LocalSessionBindingId` with custody BEFORE handing it to the harness,
    /// retiring any previously bound handle for the same association from custody afterward.
    pub fn bind_session(&self, association: &Association, provider_session_id: String) {
        let binding = self.allocate_binding();
        self.custody
            .register_session_binding(binding.clone(), association.clone());
        (self.register_harness)(provider_session_id, binding.clone());
        let previous = self
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(association.clone(), binding);
        if let Some(old_binding) = previous {
            self.custody.retire_session_binding(old_binding);
        }
    }

    /// Binds every existing session association in order (custody first, then harness).
    pub fn bind_existing_sessions<I>(&self, sessions: I)
    where
        I: IntoIterator<Item = (Association, String)>,
    {
        for (association, provider_session_id) in sessions {
            self.bind_session(&association, provider_session_id);
        }
    }

    /// Retires the current `LocalSessionBindingId` from both harness and custody.
    pub fn retire_session(&self, association: &Association, provider_session_id: &str) {
        let removed = self
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(association);
        if let Some(binding) = removed {
            (self.retire_harness)(provider_session_id, &binding);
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

#[cfg(test)]
#[path = "owner_bindings_test.rs"]
mod tests;
