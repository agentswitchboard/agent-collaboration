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
type NotifySessionClosedFn<RunKey> = Arc<dyn Fn(&str, &RunKey) + Send + Sync>;

struct ActiveSessionBinding<RunKey> {
    binding: LocalSessionBindingId,
    run: Option<RunKey>,
}

/// Allocates, registers, replaces, and retires `LocalSessionBindingId`s across approval custody
/// and a harness-side session-binding callback surface for one provider endpoint.
///
/// Each active binding can optionally record its authoritative owner `RunKey` (for example,
/// `(OwnerIncarnation, SessionGeneration)`) so a delayed close for an older run notifies only that
/// exact closing run and never retires a successor run's binding.
pub struct SessionOwnerApprovalBindings<Association, RunKey = ()> {
    custody: Arc<dyn SessionBindingCustodyPort<ManagedAssociation = Association> + Send + Sync>,
    owner_values: Arc<SessionOwnerApprovalValues>,
    clock: Arc<dyn RuntimeClock>,
    uuid_context: Arc<Mutex<ContextV7>>,
    active: Arc<Mutex<HashMap<Association, ActiveSessionBinding<RunKey>>>>,
    register_harness: RegisterHarnessFn,
    retire_harness: RetireHarnessFn,
    notify_closed: Option<NotifySessionClosedFn<RunKey>>,
}

impl<Association, RunKey> Clone for SessionOwnerApprovalBindings<Association, RunKey> {
    fn clone(&self) -> Self {
        Self {
            custody: Arc::clone(&self.custody),
            owner_values: Arc::clone(&self.owner_values),
            clock: Arc::clone(&self.clock),
            uuid_context: Arc::clone(&self.uuid_context),
            active: Arc::clone(&self.active),
            register_harness: Arc::clone(&self.register_harness),
            retire_harness: Arc::clone(&self.retire_harness),
            notify_closed: self.notify_closed.clone(),
        }
    }
}

impl<Association, RunKey> SessionOwnerApprovalBindings<Association, RunKey>
where
    Association: Clone + Eq + Hash + Send + Sync + 'static,
    RunKey: Clone + Eq + Send + Sync + 'static,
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
            notify_closed: None,
        }
    }

    #[must_use]
    pub fn with_close_notifier(
        custody: Arc<dyn SessionBindingCustodyPort<ManagedAssociation = Association> + Send + Sync>,
        owner_values: Arc<SessionOwnerApprovalValues>,
        clock: Arc<dyn RuntimeClock>,
        register_harness: impl Fn(String, LocalSessionBindingId) + Send + Sync + 'static,
        retire_harness: impl Fn(&str, &LocalSessionBindingId) + Send + Sync + 'static,
        notify_closed: impl Fn(&str, &RunKey) + Send + Sync + 'static,
    ) -> Self {
        Self {
            custody,
            owner_values,
            clock,
            uuid_context: Arc::new(Mutex::new(ContextV7::new())),
            active: Arc::new(Mutex::new(HashMap::new())),
            register_harness: Arc::new(register_harness),
            retire_harness: Arc::new(retire_harness),
            notify_closed: Some(Arc::new(notify_closed)),
        }
    }

    /// Registers a fresh `LocalSessionBindingId` with custody BEFORE handing it to the harness,
    /// retiring any previously bound handle for the same association from custody afterward.
    pub fn bind_session(&self, association: &Association, provider_session_id: String) {
        self.bind_session_inner(association, provider_session_id, None);
    }

    /// Registers a fresh `LocalSessionBindingId` stamped with its exact owner `RunKey`.
    pub fn bind_session_run(
        &self,
        association: &Association,
        provider_session_id: String,
        run: RunKey,
    ) {
        self.bind_session_inner(association, provider_session_id, Some(run));
    }

    fn bind_session_inner(
        &self,
        association: &Association,
        provider_session_id: String,
        run: Option<RunKey>,
    ) {
        let binding = self.allocate_binding();
        self.custody
            .register_session_binding(binding.clone(), association.clone());
        (self.register_harness)(provider_session_id, binding.clone());
        let previous = self
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(association.clone(), ActiveSessionBinding { binding, run });
        if let Some(old_entry) = previous {
            self.custody.retire_session_binding(old_entry.binding);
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

    /// Binds every existing session association, preserving each session's current live `RunKey`.
    pub fn bind_existing_session_runs<I>(&self, sessions: I)
    where
        I: IntoIterator<Item = (Association, String, Option<RunKey>)>,
    {
        for (association, provider_session_id, run) in sessions {
            self.bind_session_inner(&association, provider_session_id, run);
        }
    }

    /// Retires the current `LocalSessionBindingId` from both harness and custody unconditionally
    /// (used when Central itself settles/ends the entire session across all runs).
    pub fn retire_session(&self, association: &Association, provider_session_id: &str) {
        let removed = self
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(association);
        if let Some(entry) = removed {
            (self.retire_harness)(provider_session_id, &entry.binding);
            self.custody.retire_session_binding(entry.binding);
        }
    }

    /// Retires the active `LocalSessionBindingId` ONLY if its recorded `RunKey` matches
    /// `expected_run`, leaving any successor run's binding untouched.
    pub fn retire_session_run(
        &self,
        association: &Association,
        provider_session_id: &str,
        expected_run: &RunKey,
    ) -> bool {
        let removed = {
            let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
            let matches = active
                .get(association)
                .is_some_and(|entry| entry.run.as_ref() == Some(expected_run));
            if matches {
                active.remove(association)
            } else {
                None
            }
        };
        if let Some(entry) = removed {
            (self.retire_harness)(provider_session_id, &entry.binding);
            self.custody.retire_session_binding(entry.binding);
            true
        } else {
            false
        }
    }

    /// Handles an authoritative close of one exact `expected_run`: emits the exact-run close
    /// notification (if configured) and retires the binding ONLY when it still belongs to
    /// `expected_run`.
    pub fn close_session_run(
        &self,
        association: &Association,
        provider_session_id: &str,
        expected_run: &RunKey,
    ) -> bool {
        if let Some(notify) = &self.notify_closed {
            notify(provider_session_id, expected_run);
        }
        self.retire_session_run(association, provider_session_id, expected_run)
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
