//! Machine Login's projection of one workspace for a session on one machine:
//! whether the workspace exists, is active, and is one the machine may use now,
//! and which incarnation of that allowance is live.

use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query_as::query_as, types::Type,
};
use std::collections::BTreeMap;
use workspace_ids::{MachineId, WorkspaceId};

use crate::enrollment_reads::lent_read_failure;

/// Read in this order: a workspace that does not exist, then one that is not
/// active, then one the machine may not use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionWorkspaceStanding {
    Missing,
    NotActive,
    NotAllowed,
    Allowed,
}

/// Reads the workspace's directory state and the machine's live allowance for
/// it in one statement on the organization's lent transaction.
pub async fn read_session_workspace_standing<Transaction: CentralTransaction>(
    tx: &mut Transaction,
    machine_id: &MachineId,
    workspace_id: &WorkspaceId,
) -> Result<SessionWorkspaceStanding, StoreFailure>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database> + for<'q> Encode<'q, Transaction::Database>,
    Option<String>: Type<Transaction::Database> + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    let workspace = workspace_id.as_str();
    let machine = machine_id.as_str();
    #[cfg(all(test, not(target_arch = "wasm32")))]
    let _ = sqlx::query_file_as!(
        StoredSessionWorkspaceRow,
        "src/queries/read_session_workspace_standing.sql",
        workspace,
        machine
    );
    let stored = query_as::<_, StoredSessionWorkspaceRow>(include_str!(
        "queries/read_session_workspace_standing.sql"
    ))
    .bind(workspace.to_owned())
    .bind(machine.to_owned())
    .fetch_one(tx.executor())
    .await
    .map_err(lent_read_failure)?;
    stored.decode()
}

/// The incarnation of one machine's allowance into one workspace. Every
/// withdraw and re-allow advances it, so a grant minted under one allowance
/// never outlives it (`workspace-collaboration/D8`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AllowanceGeneration(i64);

impl AllowanceGeneration {
    /// A stored generation; generations start at 1.
    #[must_use]
    pub const fn from_stored(stored: i64) -> Option<Self> {
        if stored >= 1 {
            Some(Self(stored))
        } else {
            None
        }
    }
}

/// The generation of the machine's allowance into the workspace while it is
/// active; `None` when there is none or it was withdrawn.
pub async fn read_active_allowance_generation<Transaction: CentralTransaction>(
    tx: &mut Transaction,
    machine_id: &MachineId,
    workspace_id: &WorkspaceId,
) -> Result<Option<AllowanceGeneration>, StoreFailure>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    i64: Type<Transaction::Database> + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    let machine = machine_id.as_str();
    let workspace = workspace_id.as_str();
    #[cfg(all(test, not(target_arch = "wasm32")))]
    let _ = sqlx::query_file_as!(
        StoredAllowanceGenerationRow,
        "src/queries/read_machine_allowance_generation.sql",
        machine,
        workspace
    );
    let stored = query_as::<_, StoredAllowanceGenerationRow>(include_str!(
        "queries/read_machine_allowance_generation.sql"
    ))
    .bind(machine.to_owned())
    .bind(workspace.to_owned())
    .fetch_optional(tx.executor())
    .await
    .map_err(lent_read_failure)?;
    let Some(row) = stored else {
        return Ok(None);
    };
    let generation = AllowanceGeneration::from_stored(row.allowance_generation)
        .ok_or_else(|| corrupt("login_machine_allowances.allowance_generation"))?;
    match row.state.as_str() {
        "active" => Ok(Some(generation)),
        "withdrawn" => Ok(None),
        _ => Err(corrupt("login_machine_allowances.state")),
    }
}

pub async fn read_session_workspace_standings_batch<Transaction: CentralTransaction>(
    tx: &mut Transaction,
    pairs: &[(MachineId, WorkspaceId)],
) -> Result<
    BTreeMap<
        (MachineId, WorkspaceId),
        fleet_identity_protocol::DisplayStanding<SessionWorkspaceStanding>,
    >,
    StoreFailure,
>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database> + for<'q> Encode<'q, Transaction::Database>,
    Option<String>: Type<Transaction::Database> + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    if pairs.is_empty() {
        return Ok(BTreeMap::new());
    }
    let requested = serde_json::to_string(pairs).map_err(|_| corrupt("workspace pairs"))?;
    #[cfg(all(test, not(target_arch = "wasm32")))]
    let _ = sqlx::query_file_as!(
        StoredWorkspaceStandingPair,
        "src/queries/read_session_workspace_standings_batch.sql",
        requested
    );
    use sqlx_core::{from_row::FromRow, query::query, row::Row};
    let rows = query::<Transaction::Database>(include_str!(
        "queries/read_session_workspace_standings_batch.sql"
    ))
    .bind(requested)
    .fetch_all(tx.executor())
    .await
    .map_err(lent_read_failure)?;
    let mut results = BTreeMap::new();
    for row in rows {
        let machine: MachineId = row
            .try_get::<Option<String>, _>("machine_id?: String")
            .map_err(lent_read_failure)?
            .and_then(|value| value.parse().ok())
            .ok_or_else(|| corrupt("login_machines.machine_id"))?;
        let workspace: WorkspaceId = row
            .try_get::<Option<String>, _>("workspace_id?: String")
            .map_err(lent_read_failure)?
            .and_then(|value| value.parse().ok())
            .ok_or_else(|| corrupt("directory_workspaces.workspace_id"))?;
        let standing = StoredWorkspaceStandingPair::from_row(&row)
            .map_err(lent_read_failure)
            .and_then(|pair| {
                if pair.machine_id.as_deref() != Some(machine.as_str())
                    || pair.workspace_id.as_deref() != Some(workspace.as_str())
                {
                    return Err(corrupt("workspace pair"));
                }
                StoredSessionWorkspaceRow {
                    workspace_state: pair.workspace_state,
                    allowance_state: pair.allowance_state,
                }
                .decode()
            })
            .map_err(|_| fleet_identity_protocol::UnreadableStanding);
        if results.insert((machine, workspace), standing).is_some() {
            return Err(corrupt("login_machine_allowances.machine_workspace"));
        }
    }
    Ok(results)
}

#[derive(sqlx::FromRow)]
struct StoredWorkspaceStandingPair {
    #[sqlx(rename = "machine_id?: String")]
    machine_id: Option<String>,
    #[sqlx(rename = "workspace_id?: String")]
    workspace_id: Option<String>,
    workspace_state: Option<String>,
    allowance_state: Option<String>,
}

#[derive(sqlx::FromRow)]
struct StoredAllowanceGenerationRow {
    state: String,
    allowance_generation: i64,
}

#[derive(sqlx::FromRow)]
struct StoredSessionWorkspaceRow {
    workspace_state: Option<String>,
    allowance_state: Option<String>,
}

impl StoredSessionWorkspaceRow {
    fn decode(self) -> Result<SessionWorkspaceStanding, StoreFailure> {
        let active = match self.workspace_state.as_deref() {
            None => return Ok(SessionWorkspaceStanding::Missing),
            Some("active") => true,
            Some("archiving" | "archived") => false,
            Some(_) => return Err(corrupt("directory_workspaces.state")),
        };
        let allowed = match self.allowance_state.as_deref() {
            None | Some("withdrawn") => false,
            Some("active") => true,
            Some(_) => return Err(corrupt("login_machine_allowances.state")),
        };
        Ok(match (active, allowed) {
            (false, _) => SessionWorkspaceStanding::NotActive,
            (true, false) => SessionWorkspaceStanding::NotAllowed,
            (true, true) => SessionWorkspaceStanding::Allowed,
        })
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
#[path = "session_workspace_reads_test.rs"]
mod tests;
