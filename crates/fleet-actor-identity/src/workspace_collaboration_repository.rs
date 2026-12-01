//! Whether two workspaces work together, as a cross-workspace delegate needs
//! (R49). The pair is stored once, lower workspace id first, and its state
//! follows `workspace-collaboration/D1`: proposed, then active, then revoked.
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query_as::query_as, types::Type,
};
use workspace_ids::WorkspaceId;

use super::{SessionRepository, store_error};

/// A stored collaboration's state. Only an active one lets a delegate cross.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkspaceCollaborationState {
    Proposed,
    Active,
    Revoked,
}

impl WorkspaceCollaborationState {
    pub(crate) fn decode(stored: &str) -> Result<Self, StoreFailure> {
        match stored {
            "proposed" => Ok(Self::Proposed),
            "active" => Ok(Self::Active),
            "revoked" => Ok(Self::Revoked),
            _ => Err(corrupt("workspace_collaborations.state")),
        }
    }
}

#[derive(sqlx::FromRow)]
struct StoredCollaborationRow {
    state: String,
}

/// The stored pair's key: the two ids in ascending order, whichever way round
/// the delegate crosses.
fn canonical_pair<'a>(
    one: &'a WorkspaceId,
    other: &'a WorkspaceId,
) -> (&'a WorkspaceId, &'a WorkspaceId) {
    if one.as_str() < other.as_str() {
        (one, other)
    } else {
        (other, one)
    }
}

impl<Transaction: CentralTransaction> SessionRepository<'_, Transaction>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    /// Whether the two workspaces work together now (D97). A missing,
    /// proposed or revoked collaboration does not; an unknown stored state is
    /// corrupt.
    pub(crate) async fn workspaces_collaborate(
        &mut self,
        one: &WorkspaceId,
        other: &WorkspaceId,
    ) -> Result<bool, StoreFailure> {
        let (lower, higher) = canonical_pair(one, other);
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file_as!(
            StoredCollaborationRow,
            "src/queries/workspace_collaboration_state.sql",
            lower.as_str().to_owned(),
            higher.as_str().to_owned()
        );
        let row = query_as::<_, StoredCollaborationRow>(include_str!(
            "queries/workspace_collaboration_state.sql"
        ))
        .bind(lower.as_str().to_owned())
        .bind(higher.as_str().to_owned())
        .fetch_optional(self.tx.executor())
        .await
        .map_err(store_error)?;
        match row {
            None => Ok(false),
            Some(row) => Ok(WorkspaceCollaborationState::decode(&row.state)?
                == WorkspaceCollaborationState::Active),
        }
    }
}
