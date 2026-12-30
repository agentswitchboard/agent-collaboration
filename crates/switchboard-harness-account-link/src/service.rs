use crate::{
    ceremony_state::Ceremonies,
    discovery_state::Discovery,
    ports::{Failure, ProfileSignIn},
    projection_state::SyncQueue,
};
use router_clock::RuntimeClock;
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
};
use switchboard_account_contracts::AdapterPortError;
use switchboard_credential_custody::MachineHandoffSigningKey;
use switchboard_message_system::{CentralWorkPort, harness_accounts::AccountRegistration};
use tokio::sync::{Notify, watch};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use workspace_ids::{MachineId, PersonId};

pub(crate) struct Service {
    pub(crate) organization_id: String,
    pub(crate) enrollment_id: String,
    pub accounts: Arc<dyn ProfileSignIn>,
    pub machine: MachineId,
    pub owner: PersonId,
    pub root: PathBuf,
    pub identity: Arc<MachineHandoffSigningKey>,
    pub clock: Arc<dyn RuntimeClock>,
    pub entropy: fn() -> Result<[u8; 10], AdapterPortError>,
    pub central: OnceLock<CentralWorkPort>,
    pub registered: watch::Sender<Option<AccountRegistration>>,
    pub ready: watch::Sender<Option<AccountRegistration>>,
    pub key_registered: watch::Sender<Option<AccountRegistration>>,
    pub wake: Notify,
    pub snapshot_faults: std::sync::Mutex<
        std::collections::BTreeMap<switchboard_account_contracts::AccountHarnessKind, String>,
    >,
    #[cfg(test)]
    pub completed_publication_passes: std::sync::atomic::AtomicUsize,
    pub tasks: TaskTracker,
    pub shutdown: CancellationToken,
    pub ceremonies: Ceremonies,
    pub discovery: Discovery,
    pub sync_queue: SyncQueue,
}

impl Service {
    pub fn now(&self) -> i64 {
        self.clock.utc_now().timestamp_millis()
    }
    pub fn random(&self) -> Result<[u8; 10], Failure> {
        (self.entropy)().map_err(|_| Failure::Custody)
    }
}

pub(crate) enum Delivery<T> {
    Reply(T),
    Retry(&'static str),
    Reconnect,
    Stop,
}
