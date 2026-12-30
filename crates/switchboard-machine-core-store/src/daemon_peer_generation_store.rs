//! A machine's committed generation survives every daemon and broker process.
use crate::{MachineLocalStore, MachineLocalStoreError};
use sqlite_storage_maintenance::TransactionStart;
use std::path::Path;
use uuid::Uuid;
use workspace_ids::MachineId;

pub struct DaemonPeerGenerationStore(MachineLocalStore);

#[derive(Debug, thiserror::Error)]
pub enum GenerationError {
    #[error("generation storage unavailable")]
    Storage(#[from] sqlx::Error),
    #[error("invalid stored daemon generation field: {0}")]
    Corrupt(&'static str),
    #[error("daemon generation exhausted")]
    Exhausted,
    #[error("timestamp outside UUIDv7 range")]
    InvalidTime,
}

struct GenerationRow {
    id: String,
    machine_id: String,
    serving_generation: i64,
    integer_generation: bool,
}

async fn read_generation(
    connection: &mut sqlx::SqliteConnection,
    machine: &MachineId,
) -> Result<Option<i64>, GenerationError> {
    let key = machine.as_str();
    // SQLite affinity alone permits REAL or TEXT, which an integer read can truncate.
    let row = sqlx::query_as!(
        GenerationRow,
        r#"SELECT id, machine_id, serving_generation,
           (typeof(serving_generation) = 'integer') AS "integer_generation!: bool"
           FROM daemon_peer_generation WHERE machine_id = ?"#,
        key
    )
    .fetch_optional(connection)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let id = Uuid::parse_str(&row.id).map_err(|_| GenerationError::Corrupt("id"))?;
    if id.get_version_num() != 7
        || id.get_variant() != uuid::Variant::RFC4122
        || id.to_string() != row.id
    {
        return Err(GenerationError::Corrupt("id"));
    }
    if row.machine_id.parse::<MachineId>().as_ref().ok() != Some(machine) {
        return Err(GenerationError::Corrupt("machine_id"));
    }
    if !row.integer_generation || row.serving_generation < 1 {
        return Err(GenerationError::Corrupt("serving_generation"));
    }
    Ok(Some(row.serving_generation))
}

impl DaemonPeerGenerationStore {
    pub fn new(store: MachineLocalStore) -> Self {
        Self(store)
    }
    pub async fn open(path: &Path) -> Result<Self, MachineLocalStoreError> {
        MachineLocalStore::open(path).await.map(Self::new)
    }

    pub async fn close(self) -> Result<(), MachineLocalStoreError> {
        self.0.close().await
    }

    pub async fn current_generation(
        &mut self,
        machine: &MachineId,
    ) -> Result<Option<u64>, GenerationError> {
        read_generation(self.0.connection_mut().await?, machine)
            .await?
            .map(u64::try_from)
            .transpose()
            .map_err(|_| GenerationError::Corrupt("serving_generation"))
    }

    pub async fn allocate_next_generation(
        &mut self,
        machine: &MachineId,
        now_ms: i64,
    ) -> Result<u64, GenerationError> {
        self.0.allocate_daemon_generation(machine, now_ms).await
    }
}

impl MachineLocalStore {
    pub async fn allocate_daemon_generation(
        &mut self,
        machine: &MachineId,
        now_ms: i64,
    ) -> Result<u64, GenerationError> {
        let millis = u64::try_from(now_ms)
            .ok()
            .filter(|n| *n < 1 << 48)
            .ok_or(GenerationError::InvalidTime)?;
        let mut tx = self.transaction(TransactionStart::Immediate).await?;
        let next = read_generation(&mut tx, machine)
            .await?
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(GenerationError::Exhausted)?;
        let key = machine.as_str();
        if next == 1 {
            let nanos =
                u32::try_from(millis % 1000).map_err(|_| GenerationError::InvalidTime)? * 1_000_000;
            let id = Uuid::new_v7(uuid::Timestamp::from_unix(
                uuid::NoContext,
                millis / 1000,
                nanos,
            ))
            .to_string();
            sqlx::query!("INSERT INTO daemon_peer_generation (id, machine_id, serving_generation, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)", id, key, next, now_ms)
                .execute(&mut *tx).await?;
        } else {
            sqlx::query!("UPDATE daemon_peer_generation SET serving_generation = ?, updated_at = ? WHERE machine_id = ?", next, now_ms, key)
                .execute(&mut *tx).await?;
        }
        tx.commit().await?;
        u64::try_from(next).map_err(|_| GenerationError::Exhausted)
    }
}

#[cfg(test)]
#[path = "daemon_peer_generation_store_test.rs"]
mod tests;
