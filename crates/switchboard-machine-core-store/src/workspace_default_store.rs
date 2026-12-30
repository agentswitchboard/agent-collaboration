//! Host-owned preferences in machine_local.sqlite. These rows never confer access.
use crate::{MachineLocalStore, MachineLocalStoreError};
use chrono::{DateTime, SecondsFormat, Utc};
use sqlite_storage_maintenance::TransactionStart;
use std::path::Path;
use workspace_ids::WorkspaceId;

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct CanonicalFolder(String);

impl TryFrom<String> for CanonicalFolder {
    type Error = WorkspaceDefaultError;
    fn try_from(path: String) -> Result<Self, Self::Error> {
        if !path.starts_with('/')
            || path.contains('\0')
            || path
                .split('/')
                .skip(1)
                .any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(WorkspaceDefaultError::InvalidFolder);
        }
        Ok(Self(path))
    }
}
impl CanonicalFolder {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkspaceDefaultScope {
    Mac,
    Folder(CanonicalFolder),
}

impl WorkspaceDefaultScope {
    fn path(&self) -> Option<&str> {
        match self {
            Self::Mac => None,
            Self::Folder(folder) => Some(folder.as_str()),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct WorkspaceDefaults {
    pub mac: Option<WorkspaceId>,
    pub folders: Vec<(CanonicalFolder, WorkspaceId)>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClearDefault {
    Cleared,
    NotSet,
}

#[derive(Debug, thiserror::Error)]
pub enum WorkspaceDefaultError {
    #[error("workspace preference storage unavailable")]
    Storage(#[from] sqlx::Error),
    #[error("invalid stored workspace preference field {0}")]
    Corrupt(&'static str),
    #[error("provide an absolute canonical directory other than the filesystem root")]
    InvalidFolder,
}

#[derive(sqlx::FromRow)]
struct DefaultRow {
    default_id: String,
    folder_path: Option<String>,
    workspace_id: String,
    created_at: String,
    updated_at: String,
}

fn validate_time(value: &str, field: &'static str) -> Result<DateTime<Utc>, WorkspaceDefaultError> {
    value
        .parse::<DateTime<Utc>>()
        .ok()
        .filter(|parsed| parsed.to_rfc3339_opts(SecondsFormat::Nanos, true) == value)
        .ok_or(WorkspaceDefaultError::Corrupt(field))
}

fn decode_default(
    row: DefaultRow,
    result: &mut WorkspaceDefaults,
) -> Result<(), WorkspaceDefaultError> {
    use WorkspaceDefaultError::Corrupt;

    uuid::Uuid::parse_str(&row.default_id)
        .ok()
        .filter(|id| id.get_version_num() == 7 && id.to_string() == row.default_id)
        .ok_or(Corrupt("default_id"))?;
    let created = validate_time(&row.created_at, "created_at")?;
    if validate_time(&row.updated_at, "updated_at")? < created {
        return Err(Corrupt("updated_at"));
    }
    let workspace = row
        .workspace_id
        .parse()
        .map_err(|_| Corrupt("workspace_id"))?;
    match row.folder_path {
        None => result.mac = Some(workspace),
        Some(raw) => result.folders.push((
            CanonicalFolder::try_from(raw).map_err(|_| Corrupt("folder_path"))?,
            workspace,
        )),
    }
    Ok(())
}

const READ_DEFAULTS: &str = "SELECT default_id, folder_path, workspace_id, created_at, updated_at FROM workspace_defaults ORDER BY folder_path";

pub struct WorkspaceDefaultStore(MachineLocalStore);

impl WorkspaceDefaultStore {
    pub async fn open(path: &Path) -> Result<Self, MachineLocalStoreError> {
        MachineLocalStore::open(path).await.map(Self)
    }
    pub async fn close(self) -> Result<(), MachineLocalStoreError> {
        self.0.close().await
    }

    pub async fn read(&mut self) -> Result<WorkspaceDefaults, WorkspaceDefaultError> {
        self.read_validated(false).await
    }

    /// Selection needs every preference, since a missing folder could change the chosen workspace.
    pub async fn read_complete(&mut self) -> Result<WorkspaceDefaults, WorkspaceDefaultError> {
        self.read_validated(true).await
    }

    async fn read_validated(
        &mut self,
        require_complete: bool,
    ) -> Result<WorkspaceDefaults, WorkspaceDefaultError> {
        use sqlx::FromRow;
        let rows = sqlx::query(READ_DEFAULTS)
            .fetch_all(self.0.connection_mut().await?)
            .await?;
        let mut result = WorkspaceDefaults::default();
        for row in rows {
            if let Err(error) = DefaultRow::from_row(&row)
                .map_err(WorkspaceDefaultError::from)
                .and_then(|row| decode_default(row, &mut result))
            {
                if require_complete {
                    return Err(error);
                }
                tracing::warn!(
                    table = "workspace_defaults",
                    row_id = "unreadable",
                    reason = "invalid_default"
                );
            }
        }
        Ok(result)
    }

    pub async fn set(
        &mut self,
        scope: &WorkspaceDefaultScope,
        workspace: &WorkspaceId,
        now: DateTime<Utc>,
    ) -> Result<(), WorkspaceDefaultError> {
        let mut tx = self.0.transaction(TransactionStart::Immediate).await?;
        let path = scope.path();
        let id = uuid::Uuid::now_v7().to_string();
        let at = now.to_rfc3339_opts(SecondsFormat::Nanos, true);
        let workspace = workspace.as_str();
        sqlx::query!("INSERT INTO workspace_defaults(default_id,folder_path,workspace_id,created_at,updated_at)
            VALUES (?1,?2,?3,?4,?4)
            ON CONFLICT(COALESCE(folder_path,'')) DO UPDATE SET workspace_id=excluded.workspace_id,
            updated_at=max(workspace_defaults.updated_at,excluded.updated_at)",id,path,workspace,at)
            .execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn clear(
        &mut self,
        scope: &WorkspaceDefaultScope,
    ) -> Result<ClearDefault, WorkspaceDefaultError> {
        let mut tx = self.0.transaction(TransactionStart::Immediate).await?;
        let path = scope.path();
        let changed = sqlx::query!(
            "DELETE FROM workspace_defaults WHERE folder_path IS ?",
            path
        )
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(if changed == 0 {
            ClearDefault::NotSet
        } else {
            ClearDefault::Cleared
        })
    }
}

#[cfg(test)]
#[path = "workspace_default_store_test.rs"]
mod tests;

#[cfg(test)]
#[path = "workspace_default_cost_test.rs"]
mod cost_tests;
