//! Authorization on the live organization loan, before any forwarded Mac call.
use super::{
    CentralSessionId, ColumnIndex, Context, Database, Decode, Encode, IntoArguments,
    OrganizationTransaction, PresentedSessionSecret, SessionRef, SessionService,
    SessionWorkspaceStanding, StoreFailure, Type, ValidatedMachineConnection,
    read_session_workspace_standing,
};
use crate::{RegisteredSessionRecord, RegisteredSessionState as Standing};
use workspace_ids::WorkspaceId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteSessionDenial {
    NotAuthorized,
    CrossWorkspaceDenied,
    NotFound,
    WorkspaceNotAllowed,
    CallerNotReached,
}

use RemoteSessionDenial as Denial;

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
    pub async fn authorize_workspace_listing(
        &mut self,
        connection: &ValidatedMachineConnection,
        caller: &CentralSessionId,
        proof: &PresentedSessionSecret,
        requested: Option<&WorkspaceId>,
        context: &mut Context<'_>,
    ) -> Result<Result<WorkspaceId, Denial>, StoreFailure> {
        let Some(workspace) = self
            .workspace_for_remote_caller(connection, caller, proof, context)
            .await?
        else {
            return Ok(Err(Denial::NotAuthorized));
        };
        if requested.is_some_and(|id| id != &workspace) {
            return Ok(Err(Denial::CrossWorkspaceDenied));
        }
        Ok(Ok(workspace))
    }

    /// Stage, submission and part reads share the same authority. The operation decides
    /// whether its current standing permits a new turn or only a previous answer.
    pub async fn authorize_prompt_target(
        &mut self,
        connection: &ValidatedMachineConnection,
        caller: &CentralSessionId,
        proof: &PresentedSessionSecret,
        address: &SessionRef,
        context: &mut Context<'_>,
    ) -> Result<Result<(RegisteredSessionRecord, String), Denial>, StoreFailure> {
        let Some(workspace) = self
            .workspace_for_remote_caller(connection, caller, proof, context)
            .await?
        else {
            return Ok(Err(Denial::NotAuthorized));
        };
        let Some(row) = self
            .lookup_registered_session_by_address(connection.organization_id(), address)
            .await?
        else {
            return Ok(Err(Denial::NotFound));
        };
        if row.workspace_id != workspace {
            return Ok(Err(Denial::CrossWorkspaceDenied));
        }
        if row.address != *address || matches!(row.state, Standing::Detached { .. }) {
            return Ok(Err(Denial::NotFound));
        }
        if read_session_workspace_standing(self.repository.tx, &address.machine_id, &workspace)
            .await?
            != SessionWorkspaceStanding::Allowed
        {
            return Ok(Err(Denial::WorkspaceNotAllowed));
        }
        let label =
            fleet_machine_login::read_machine_label(self.repository.tx, &address.machine_id)
                .await?
                .ok_or(StoreFailure::Unavailable)?;
        Ok(Ok((row, label.as_str().to_owned())))
    }

    /// A target that closed during its turn still owns the settlement.
    pub async fn authorize_prompt_report(
        &mut self,
        connection: &ValidatedMachineConnection,
        source: &SessionRef,
        caller_id: &CentralSessionId,
    ) -> Result<Result<RegisteredSessionRecord, Denial>, StoreFailure> {
        let org = connection.organization_id();
        if &source.machine_id != connection.machine_id() {
            return Ok(Err(Denial::NotAuthorized));
        }
        let Some(reporting) = self
            .lookup_registered_session_by_address(org, source)
            .await?
        else {
            return Ok(Err(Denial::NotAuthorized));
        };
        if &reporting.enrollment_id != connection.enrollment_id()
            || reporting.address != *source
            || matches!(reporting.state, Standing::Detached { .. })
        {
            return Ok(Err(Denial::NotAuthorized));
        }
        let Some(caller) = self.lookup_registered_session_by_id(org, caller_id).await? else {
            return Ok(Err(Denial::CallerNotReached));
        };
        if caller.workspace_id != reporting.workspace_id {
            return Ok(Err(Denial::CrossWorkspaceDenied));
        }
        if !matches!(caller.state, Standing::Active {}) {
            return Ok(Err(Denial::CallerNotReached));
        }
        Ok(Ok(caller))
    }
}
