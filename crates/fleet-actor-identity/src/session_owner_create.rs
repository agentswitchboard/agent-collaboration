//! A signed-in Owner's remote create (`workspace-collaboration/DEL-04`, D8).
//!
//! Before Central mints the grant it reads the Owner's active membership with
//! `UseMachines` and the target machine's live allowance into the workspace,
//! and binds both incarnations into the grant. The target's registration
//! re-reads them, with the Owner's floors and deadline, inside its own
//! transaction: a removal, a remove and re-add, an allowance withdrawn and
//! re-allowed, or a changed floor in flight registers nothing.
use super::SessionService;
use crate::session_repository::session_reattach_repository::ActiveMembership;
use crate::{OwnerCreateCaller, OwnerCreateWitness, RemoteCreateAuthorizationRefusal};
use central_engine_model::EngineTime;
use central_storage::StoreFailure;
use fleet_identity_protocol::{OrganizationId, RegisterSessionRefusal};
use fleet_lent_transaction::OrganizationTransaction;
use fleet_machine_login::read_active_allowance_generation;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::{MachineId, WorkspaceId};
use workspace_model::workspace_membership::WorkspacePermission;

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
    /// Check that the Owner may start sessions in an active workspace the
    /// target machine is allowed into, and return the standing the grant is
    /// minted under.
    pub async fn authorize_owner_remote_create(
        &mut self,
        caller: &OwnerCreateCaller,
        target_machine_id: &MachineId,
        workspace_id: &WorkspaceId,
    ) -> Result<
        Result<
            (OwnerCreateWitness, fleet_identity_protocol::EnrollmentId),
            RemoteCreateAuthorizationRefusal,
        >,
        StoreFailure,
    > {
        // The membership comes first: an unjoined Owner learns nothing about
        // the workspace or the machine.
        let Some(membership) = self.uses_machines(workspace_id, &caller.person_id).await? else {
            return Ok(Err(RemoteCreateAuthorizationRefusal::NotPermitted));
        };
        let enrollment_id = match self
            .check_target_workspace(target_machine_id, None, workspace_id)
            .await?
        {
            Ok(id) => id,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let Some(allowance_generation) =
            read_active_allowance_generation(self.repository.tx, target_machine_id, workspace_id)
                .await?
        else {
            return Ok(Err(RemoteCreateAuthorizationRefusal::WorkspaceNotAllowed));
        };
        Ok(Ok((
            OwnerCreateWitness {
                person_id: caller.person_id.clone(),
                membership_generation: membership.generation,
                organization_revision: caller.organization_revision,
                person_revision: caller.person_revision,
                valid_until_ms: caller.valid_until_ms,
                allowance_generation,
            },
            enrollment_id,
        )))
    }

    /// Re-read every part of the Owner's witness inside the registration
    /// transaction. `None` means the grant still stands.
    pub(super) async fn owner_witness_refusal(
        &mut self,
        organization_id: &OrganizationId,
        witness: &OwnerCreateWitness,
        target_machine_id: &MachineId,
        workspace_id: &WorkspaceId,
        now: EngineTime,
    ) -> Result<Option<RegisterSessionRefusal>, StoreFailure> {
        let member_unchanged = self
            .uses_machines(workspace_id, &witness.person_id)
            .await?
            .is_some_and(|membership| membership.generation == witness.membership_generation);
        if !member_unchanged
            || now.timestamp_millis() >= witness.valid_until_ms.0
            || !self
                .repository
                .owner_floors_still_match(
                    organization_id,
                    &witness.person_id,
                    witness.organization_revision,
                    witness.person_revision,
                )
                .await?
        {
            return Ok(Some(RegisterSessionRefusal::CreatorNotAllowed {}));
        }
        let allowance =
            read_active_allowance_generation(self.repository.tx, target_machine_id, workspace_id)
                .await?;
        if allowance != Some(witness.allowance_generation) {
            return Ok(Some(RegisterSessionRefusal::WorkspaceNotAllowed {}));
        }
        Ok(None)
    }

    /// The person's active membership when its role may use machines.
    async fn uses_machines(
        &mut self,
        workspace_id: &WorkspaceId,
        person_id: &workspace_ids::PersonId,
    ) -> Result<Option<ActiveMembership>, StoreFailure> {
        Ok(self
            .repository
            .active_membership(workspace_id, person_id)
            .await?
            .filter(|membership| {
                membership
                    .role
                    .permissions()
                    .contains(WorkspacePermission::UseMachines)
            }))
    }
}
