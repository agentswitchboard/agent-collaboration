//! Central's registration of a hub session as its log header records it (D43): looked up from
//! the provider store, carried by the session's first lasting save, and bound once.

use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

use switchboard_session_log::{SessionLogKey, SessionRegistrationBinding};

use crate::SessionLogWriter;

/// Binds Central's registration to the session's log header once Central has registered it
/// (D43); a local-only session has none and stays invisible to remote readers.
///
/// A save of lasting facts resolves the registration before it is submitted (from the cache,
/// or by a lookup while the session is unbound), so the header gets its workspace in the same
/// commit as those events. The lookup after a batch reaches its readers binds a header whose
/// session Central registered after its first save.
pub struct RegistrationLookup {
    hub: std::sync::Weak<crate::ProviderSessionEventHub>,
    session: message_board::SessionRef,
    bound: AtomicBool,
    /// Central's registration once a lookup has found it.
    known: Mutex<Option<SessionRegistrationBinding>>,
}

/// What a lasting save can carry without waiting.
pub(crate) enum RegistrationForSave {
    /// The header already has its registration, or a found registration is cached: the save
    /// can be submitted now.
    Ready(Option<SessionRegistrationBinding>),
    /// Nothing is known yet: the save must look the registration up before it is submitted.
    NeedsLookup,
}

impl RegistrationLookup {
    #[must_use]
    pub fn new(
        hub: std::sync::Weak<crate::ProviderSessionEventHub>,
        session: message_board::SessionRef,
    ) -> Self {
        Self {
            hub,
            session,
            bound: AtomicBool::new(false),
            known: Mutex::default(),
        }
    }

    /// The hub the session's batches are staged on, while it still runs.
    pub(crate) fn hub(&self) -> Option<std::sync::Arc<crate::ProviderSessionEventHub>> {
        self.hub.upgrade()
    }

    /// The hub session this lookup is for.
    pub(crate) const fn session(&self) -> &message_board::SessionRef {
        &self.session
    }

    fn is_bound(&self) -> bool {
        self.bound.load(Ordering::Acquire)
    }

    fn cached(&self) -> Option<SessionRegistrationBinding> {
        self.known
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The registration a save can carry without a lookup, if that much is settled.
    pub(crate) fn for_save_now(&self) -> RegistrationForSave {
        if self.is_bound() {
            return RegistrationForSave::Ready(None);
        }
        match self.cached() {
            Some(binding) => RegistrationForSave::Ready(Some(binding)),
            None => RegistrationForSave::NeedsLookup,
        }
    }

    /// The registration a save should record on the header: none once bound, else the cached
    /// one, else Central's registration read from the provider store (cached when found).
    pub(crate) async fn resolve_for_save(&self) -> Option<SessionRegistrationBinding> {
        match self.for_save_now() {
            RegistrationForSave::Ready(binding) => binding,
            RegistrationForSave::NeedsLookup => self.look_up().await,
        }
    }

    /// Reads Central's registration from the provider store and caches it when found.
    async fn look_up(&self) -> Option<SessionRegistrationBinding> {
        let hub = self.hub.upgrade()?;
        let (central_session_id, workspace_id) = hub.registered_workspace(&self.session).await?;
        let binding = SessionRegistrationBinding {
            central_session_id,
            workspace_id: Some(workspace_id),
        };
        *self.known.lock().unwrap_or_else(PoisonError::into_inner) = Some(binding.clone());
        Some(binding)
    }

    /// A save that carried the registration committed: its group gave the session its header
    /// and bound it in the same transaction.
    pub(crate) fn bound_by_save(&self) {
        self.bound.store(true, Ordering::Release);
    }

    /// The fallback after a batch reached its readers: binds the registration on an existing
    /// header that does not have it yet.
    pub(crate) async fn bind_once(&self, writer: &SessionLogWriter, key: &SessionLogKey) {
        if self.is_bound() {
            return;
        }
        let Some(binding) = self.look_up().await else {
            return;
        };
        if matches!(
            writer
                .bind_registration(
                    key,
                    &binding.central_session_id,
                    binding.workspace_id.as_ref()
                )
                .await,
            Ok(true)
        ) {
            self.bound.store(true, Ordering::Release);
        }
    }
}
