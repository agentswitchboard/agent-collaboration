//! D92 live standing, without substituting it for D119 revision pins.
use super::{SessionLookupScope, SessionService};
use central_storage::StoreFailure;
use fleet_lent_transaction::OrganizationTransaction;
use workspace_model::workspace_membership::WorkspacePermission;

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
    pub(super) async fn owner_may_start(
        &mut self,
        target: &SessionLookupScope,
        workspace: &WorkspaceId,
    ) -> Result<bool, StoreFailure> {
        let Some(owner) = self
            .repository
            .enrolled_machine_owner(&target.machine_id, &target.enrollment_id)
            .await?
        else {
            return Ok(false);
        };
        let organization = self.repository.tx.organization_id().clone();
        if self
            .repository
            .active_standing_revisions(&organization, &owner)
            .await?
            .is_none()
        {
            return Ok(false);
        }
        Ok(self
            .repository
            .active_membership(workspace, &owner)
            .await?
            .is_some_and(|membership| {
                membership
                    .role
                    .permissions()
                    .contains(WorkspacePermission::UseMachines)
            }))
    }
}
