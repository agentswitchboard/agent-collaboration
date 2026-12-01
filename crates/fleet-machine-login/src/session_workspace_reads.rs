//! Machine Login's projection of one workspace for a session on one machine:
//! whether the workspace exists, is active, and is one the machine may use now.

use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query_as::query_as, types::Type,
};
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
