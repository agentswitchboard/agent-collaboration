//! Which workspace a registering session works in (R48, R49).
use super::{SessionLookupScope, SessionService};
use central_storage::StoreFailure;
use fleet_identity_protocol::RegisterSessionRefusal;
use fleet_lent_transaction::OrganizationTransaction;
use fleet_machine_login::{SessionWorkspaceStanding, read_session_workspace_standing};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::WorkspaceId;

impl<Transaction: OrganizationTransaction> SessionService<'_, Transaction>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<String>: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<i64>: Type<Transaction::Database> + for<'r> Decode<'r, Transaction::Database>,
    i64: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    /// Reject a workspace override before inspecting the target workspace.
    pub(super) async fn resolve_workspace(
        &mut self,
        caller: &SessionLookupScope,
        parent_workspace: Option<WorkspaceId>,
        requested: Option<WorkspaceId>,
    ) -> Result<Result<WorkspaceId, RegisterSessionRefusal>, StoreFailure> {
        let workspace = match (requested, parent_workspace) {
            (None, None) => return Ok(Err(RegisterSessionRefusal::WorkspaceRequired {})),
            (Some(selected), Some(parent)) if selected != parent => {
                return Ok(Err(RegisterSessionRefusal::CrossWorkspaceDelegateDenied {}));
            }
            (Some(selected), _) | (None, Some(selected)) => selected,
        };
        let refusal = match read_session_workspace_standing(
            self.repository.tx,
            &caller.machine_id,
            &workspace,
        )
        .await?
        {
            SessionWorkspaceStanding::Allowed => None,
            SessionWorkspaceStanding::Missing => Some(RegisterSessionRefusal::WorkspaceNotFound {}),
            SessionWorkspaceStanding::NotActive => {
                Some(RegisterSessionRefusal::WorkspaceNotActive {})
            }
            SessionWorkspaceStanding::NotAllowed => {
                Some(RegisterSessionRefusal::WorkspaceNotAllowed {})
            }
        };
        if let Some(refusal) = refusal {
            return Ok(Err(refusal));
        }
        Ok(Ok(workspace))
    }
}
