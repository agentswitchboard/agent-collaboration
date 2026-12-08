//! Tokio separate-restore-domain KEK ledger (`<central root>/kek_ledger.sqlite`)
//! and org-store SQLite inventory helpers (Track 1 v5 §4.6).

use crate::object_storage::{ObjectStorage, PostOpenHook};
use central_storage::{BatchOutcome, ReadOutcome, Statement, StatementBatch, StoreFailure};
use collaboration_central_core::kek_ledger::{
    KekLedgerError, KekLedgerPort, KekLedgerStore, KekReservation, SerializedTransactionStore,
    SerializedTxWork, StatementStore,
};
use collaboration_central_core::org_kek_fence::sync_org_floor_from_ledger;
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{Clock, IdSource, SyncTime};
use fleet_storage_schema::workspace_migrations::{central_migrator, kek_ledger_migrator};
use fleet_store_sqlx::SqliteObjectStore;
use std::io;
use std::ops::ControlFlow;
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

impl SerializedTransactionStore for ObjectStorage {
    async fn run_serialized<Applied, Rejected, Work>(
        &self,
        work: Work,
    ) -> Result<ControlFlow<Rejected, Applied>, StoreFailure>
    where
        Applied: Send + 'static,
        Rejected: Send + 'static,
        Work: SerializedTxWork<Applied, Rejected>,
    {
        ObjectStorage::run_serialized_transaction(self, work).await
    }
}

/// Direct `StatementStore` view over a freshly opened `SqliteObjectStore` used
/// inside `ObjectStorage::opened()` so automatic open-time floor sync never
/// re-enters `ObjectStorage`'s `OnceCell`.
struct OpenedSqliteStore<'a>(&'a SqliteObjectStore);

impl StatementStore for OpenedSqliteStore<'_> {
    async fn run_batch(&self, batch: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        let (outcome, _) = self
            .0
            .run_batch(batch, async |_| Err(StoreFailure::Unavailable))
            .await?;
        Ok(outcome)
    }

    async fn read(&self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        self.0.read(statement).await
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

/// Builds the post-open hook that synchronizes `org_kek_commit_floor` from the
/// separate-restore-domain `NativeKekLedger` on org-store creation and every open
/// (Track 1 v5 §4.6).
pub(crate) fn kek_floor_sync_hook(
    ledger: Arc<NativeKekLedger>,
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdSource>,
) -> PostOpenHook {
    Arc::new(move |opened: &SqliteObjectStore| {
        let ledger = ledger.clone();
        let clock = SharedClock(clock.clone());
        let ids = SharedIdSource(ids.clone());
        Box::pin(async move {
            let view = OpenedSqliteStore(opened);
            sync_org_floor_from_ledger(&view, ledger.as_ref(), &clock, &ids)
                .await
                .map(|_| ())
                .map_err(|error| {
                    tracing::error!(?error, "org KEK commit floor sync failed on open");
                    StoreFailure::Unavailable
                })
        })
    })
}

/// Opens one Tokio org store at `<central_root>/central/<org_id>.sqlite` with
/// the production `central_migrator()` and automatic open-time `KekLedger`
/// floor synchronization (Track 1 v5 §4.6).
#[must_use]
pub fn open_tokio_org_store(
    central_root: &Path,
    organization_id: &OrganizationId,
    ledger: Arc<NativeKekLedger>,
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdSource>,
) -> ObjectStorage {
    let dir = central_root.join("central");
    let path = dir.join(format!("{}.sqlite", organization_id.as_str()));
    ObjectStorage::new(path, Arc::new(central_migrator()))
        .with_post_open_hook(kek_floor_sync_hook(ledger, clock, ids))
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
