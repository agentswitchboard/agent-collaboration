//! Tokio separate-restore-domain KEK ledger (`<central root>/kek_ledger.sqlite`)
//! and org-store SQLite inventory helpers (Track 1 v5 §4.6).

use crate::object_storage::ObjectStorage;
use central_storage::{BatchOutcome, ReadOutcome, Statement, StatementBatch, StoreFailure};
use collaboration_central_core::kek_ledger::{
    KekLedgerError, KekLedgerPort, KekLedgerStore, KekReservation, StatementStore,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{Clock, IdSource, SyncTime};
use fleet_storage_schema::workspace_migrations::{central_migrator, kek_ledger_migrator};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;

impl StatementStore for ObjectStorage {
    async fn run_batch(&self, batch: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        ObjectStorage::run_batch(self, batch).await
    }

    async fn read(&self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        ObjectStorage::read(self, statement).await
    }
}

struct SharedClock(Arc<dyn Clock>);

impl Clock for SharedClock {
    fn now(&self) -> SyncTime {
        self.0.now()
    }
}

struct SharedIdSource(Arc<dyn IdSource>);

impl IdSource for SharedIdSource {
    fn new_id(&self) -> Uuid {
        self.0.new_id()
    }
}

/// Separate-restore-domain KEK ledger stored at `<central_root>/kek_ledger.sqlite`.
/// Never stored inside an `<org>.sqlite` database.
pub struct NativeKekLedger {
    path: PathBuf,
    storage: ObjectStorage,
    clock: SharedClock,
    ids: SharedIdSource,
}

impl NativeKekLedger {
    /// Opens `<central_root>/kek_ledger.sqlite` using `kek_ledger_migrator()`.
    #[must_use]
    pub fn open_under_root(
        central_root: &Path,
        clock: Arc<dyn Clock>,
        ids: Arc<dyn IdSource>,
    ) -> Self {
        let path = central_root.join("kek_ledger.sqlite");
        let storage = ObjectStorage::new(path.clone(), Arc::new(kek_ledger_migrator()));
        Self {
            path,
            storage,
            clock: SharedClock(clock),
            ids: SharedIdSource(ids),
        }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn storage(&self) -> &ObjectStorage {
        &self.storage
    }

    pub async fn close(&self) {
        self.storage.close().await;
    }

    fn ops(&self) -> KekLedgerStore<'_, ObjectStorage, SharedClock, SharedIdSource> {
        KekLedgerStore::new(&self.storage, &self.clock, &self.ids)
    }
}

impl KekLedgerPort for NativeKekLedger {
    async fn reserve(&self, write_generation: u32) -> Result<KekReservation, KekLedgerError> {
        self.ops().reserve(write_generation).await
    }

    async fn raise_write_floor(&self, generation: u32) -> Result<u32, KekLedgerError> {
        self.ops().raise_write_floor(generation).await
    }

    async fn write_floor(&self) -> Result<u32, KekLedgerError> {
        self.ops().write_floor().await
    }

    async fn reservations_committed(&self, generation: u32) -> Result<u64, KekLedgerError> {
        self.ops().reservations_committed(generation).await
    }
}

#[cfg(feature = "test-support")]
impl collaboration_central_core::kek_ledger::KekLedgerTestSupport for NativeKekLedger {
    async fn seed_reservation_count(
        &self,
        generation: u32,
        count: u64,
    ) -> Result<(), KekLedgerError> {
        self.ops().seed_reservation_count(generation, count).await
    }
}

/// Opens one Tokio org store at `<central_root>/central/<org_id>.sqlite` with
/// the production `central_migrator()`.
#[must_use]
pub fn open_tokio_org_store(
    central_root: &Path,
    organization_id: &OrganizationId,
) -> ObjectStorage {
    let dir = central_root.join("central");
    let path = dir.join(format!("{}.sqlite", organization_id.as_str()));
    ObjectStorage::new(path, Arc::new(central_migrator()))
}

/// Enumerates all inventoried Tokio org stores under `<central_root>/central/*.sqlite`
/// (Plan Decision 6).
pub fn enumerate_tokio_org_stores(
    central_root: &Path,
) -> io::Result<Vec<(OrganizationId, PathBuf)>> {
    let dir = central_root.join("central");
    let mut stores = Vec::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(stores),
        Err(err) => return Err(err),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("sqlite") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if let Ok(org_id) =
            serde_json::from_value::<OrganizationId>(serde_json::Value::String(stem.to_owned()))
        {
            stores.push((org_id, path));
        }
    }
    stores.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    Ok(stores)
}
