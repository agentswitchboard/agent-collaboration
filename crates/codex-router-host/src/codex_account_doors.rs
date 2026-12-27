//! The doors of the Codex accounts' servers, and how a check of an account reaches its own.
//! The accounts are composed from these, so nothing here knows the accounts.
use codex_account_adapter::{
    AppServerLifecycleOwner, CodexAdapterError, CodexLifecycleFences, CodexRpcTransport,
    CodexTransportConnector, DoorAvailability, ProfileHomeSpec, UnixSocketCodexConnector,
    UnixSocketCodexTransport, wire::CodexWireNotification,
};
use futures_util::future::BoxFuture;
use router_clock::RuntimeClock;
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::Duration,
};
use switchboard_account_contracts::{AccountProfileId, SessionLoadFences};
use switchboard_account_controller::{WorkLease, WorkerPoolError};

/// The doors of the Codex accounts' servers.
pub struct CodexDoors(Arc<Mutex<AppServerLifecycleOwner>>);

impl CodexDoors {
    pub(crate) fn new(clock: Arc<dyn RuntimeClock>, crash_backoff: Duration) -> Self {
        let owner = AppServerLifecycleOwner::new(clock, crash_backoff);
        Self(Arc::new(Mutex::new(owner)))
    }

    pub(crate) fn owner(
        &self,
    ) -> Result<MutexGuard<'_, AppServerLifecycleOwner>, CodexAdapterError> {
        self.0
            .lock()
            .map_err(|_| CodexAdapterError::TransportUnavailable)
    }

    pub(crate) fn fences(&self) -> Arc<dyn SessionLoadFences> {
        Arc::new(CodexLifecycleFences(self.0.clone()))
    }

    pub(crate) fn door_availability(
        &self,
        id: AccountProfileId,
    ) -> Result<DoorAvailability, CodexAdapterError> {
        Ok(self.owner()?.door_availability(id))
    }
}

/// Keeps an account's server running for a check that needs one.
pub(crate) trait RunCodexServer: Send + Sync {
    /// The server runs, and is not stopped for a new login, while the lease is held.
    fn keep_running(
        &self,
        profile: AccountProfileId,
    ) -> BoxFuture<'_, Result<WorkLease, WorkerPoolError>>;
}

/// The accounts exist before their servers do, and know them only weakly, so they never keep
/// them alive (T-0083). Without servers a check reaches whatever answers on the socket.
#[derive(Clone, Default)]
pub(crate) struct CodexServersSlot(Arc<Mutex<Option<Weak<dyn RunCodexServer>>>>);

impl CodexServersSlot {
    pub(crate) fn install<T: RunCodexServer + 'static>(&self, servers: &Arc<T>) {
        let servers: Weak<T> = Arc::downgrade(servers);
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(servers);
    }

    fn installed(&self) -> Option<Weak<dyn RunCodexServer>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Checks of a login and of its usage talk to the account's own server, which is started for
/// them when it does not run.
pub struct WorkerBackedCodexConnector {
    socket: UnixSocketCodexConnector,
    servers: CodexServersSlot,
}

impl WorkerBackedCodexConnector {
    pub(crate) fn new(socket: UnixSocketCodexConnector, servers: CodexServersSlot) -> Self {
        Self { socket, servers }
    }
}

pub struct WorkerBackedCodexTransport {
    transport: UnixSocketCodexTransport,
    _running: Option<WorkLease>,
}

impl CodexTransportConnector for WorkerBackedCodexConnector {
    type Transport = WorkerBackedCodexTransport;
    fn starts_the_server(&self) -> bool {
        self.servers.installed().is_some()
    }
    async fn connect(&self, spec: &ProfileHomeSpec) -> Result<Self::Transport, CodexAdapterError> {
        let running = match self.servers.installed() {
            None => None,
            Some(servers) => {
                let servers = servers
                    .upgrade()
                    .ok_or(CodexAdapterError::TransportUnavailable)?;
                let running = servers.keep_running(spec.profile_id).await;
                Some(running.map_err(|error| {
                    tracing::warn!(%error, "a Codex account could not be checked");
                    CodexAdapterError::TransportUnavailable
                })?)
            }
        };
        Ok(WorkerBackedCodexTransport {
            transport: self.socket.connect(spec).await?,
            _running: running,
        })
    }
}

impl CodexRpcTransport for WorkerBackedCodexTransport {
    async fn request(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, CodexAdapterError> {
        self.transport.request(method, params).await
    }
    async fn next_notification(
        &mut self,
    ) -> Result<Option<CodexWireNotification>, CodexAdapterError> {
        self.transport.next_notification().await
    }
}
