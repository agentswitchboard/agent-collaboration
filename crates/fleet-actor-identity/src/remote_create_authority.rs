//! Validate a remote start against the current creator and destination enrollment.
use super::{
    AuthenticatedRemoteCreateParent, CentralSessionId, ColumnIndex, Context, Database, Decode,
    Encode, GrantedSessionKind, IntoArguments, MachineId, OrganizationTransaction,
    ParentAttachmentFence, PresentedSessionSecret, RemoteCreateAuthorizationRefusal,
    SessionLookupScope, SessionProofRefusal, SessionService, SessionWorkspaceStanding,
    StoreFailure, Type, ValidatedMachineConnection, WorkspaceId, corrupt,
    read_session_workspace_standing,
};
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
    /// Authenticate a live parent below the depth limit and check target-machine
    /// workspace equality and live standing before Central mints a remote-create grant.
    #[expect(
        clippy::too_many_arguments,
        reason = "The authenticated creator, destination, workspace and kind are independent grant constraints."
    )]
    pub async fn authorize_parent_remote_create(
        &mut self,
        connection: &ValidatedMachineConnection,
        parent_session_id: &CentralSessionId,
        presented: &PresentedSessionSecret,
        target_machine_id: &MachineId,
        requested_workspace: Option<WorkspaceId>,
        requested_kind: GrantedSessionKind,
        context: &mut Context<'_>,
    ) -> Result<
        Result<AuthenticatedRemoteCreateParent, RemoteCreateAuthorizationRefusal>,
        StoreFailure,
    > {
        let live = match self
            .checked_session(connection, parent_session_id, presented, None)
            .await?
        {
            Ok(live) => live,
            Err(SessionProofRefusal::SessionEnded | SessionProofRefusal::SessionClosed) => {
                return Ok(Err(RemoteCreateAuthorizationRefusal::ParentNotActive));
            }
            Err(SessionProofRefusal::WorkspaceNotAllowed) => {
                return Ok(Err(RemoteCreateAuthorizationRefusal::WorkspaceNotAllowed));
            }
            Err(
                SessionProofRefusal::NoSecret
                | SessionProofRefusal::NoSuchSession
                | SessionProofRefusal::WrongSecret,
            ) => {
                return Ok(Err(
                    RemoteCreateAuthorizationRefusal::AuthenticationRequired,
                ));
            }
        };
        if !self.creator_may_start(&live, requested_kind).await? {
            return Ok(Err(RemoteCreateAuthorizationRefusal::CreatorNotAllowed));
        }
        let parent_workspace = live.launch.workspace_id.clone();
        let parent_attachment = ParentAttachmentFence {
            machine_id: live.attachment.machine_id.clone(),
            enrollment_id: live.attachment.enrollment_id.clone(),
            agent_session_id: live.attachment.agent_session_id.clone(),
            attachment_generation: live.attachment.generation,
        };
        let resolved_workspace = requested_workspace.unwrap_or_else(|| parent_workspace.clone());
        let target_enrollment_id = match self
            .check_target_workspace(
                target_machine_id,
                Some(&parent_workspace),
                &resolved_workspace,
            )
            .await?
        {
            Err(refusal) => return Ok(Err(refusal)),
            Ok(enrollment) => enrollment,
        };
        let target_machine_label =
            fleet_machine_login::read_machine_label(self.repository.tx, target_machine_id)
                .await?
                .ok_or_else(|| corrupt("login_machines.label"))?;
        self.confirm_secret(live, context).await?;
        Ok(Ok(AuthenticatedRemoteCreateParent {
            target_machine_label,
            target_enrollment_id,
            parent_central_session_id: parent_session_id.clone(),
            parent_attachment,
            resolved_workspace_id: resolved_workspace,
        }))
    }

    pub(in crate::session_service) async fn check_target_workspace(
        &mut self,
        target_machine_id: &MachineId,
        parent_workspace: Option<&WorkspaceId>,
        workspace_id: &WorkspaceId,
    ) -> Result<
        Result<fleet_identity_protocol::EnrollmentId, RemoteCreateAuthorizationRefusal>,
        StoreFailure,
    > {
        if parent_workspace.is_some_and(|parent| parent != workspace_id) {
            return Ok(Err(
                RemoteCreateAuthorizationRefusal::CrossWorkspaceDelegateDenied,
            ));
        }
        match read_session_workspace_standing(self.repository.tx, target_machine_id, workspace_id)
            .await?
        {
            SessionWorkspaceStanding::Allowed => {}
            SessionWorkspaceStanding::Missing => {
                return Ok(Err(RemoteCreateAuthorizationRefusal::WorkspaceNotFound));
            }
            SessionWorkspaceStanding::NotActive => {
                return Ok(Err(RemoteCreateAuthorizationRefusal::WorkspaceNotActive));
            }
            SessionWorkspaceStanding::NotAllowed => {
                return Ok(Err(RemoteCreateAuthorizationRefusal::WorkspaceNotAllowed));
            }
        }
        let Some(enrollment_id) = fleet_machine_login::read_current_session_enrollment(
            self.repository.tx,
            target_machine_id,
        )
        .await?
        else {
            return Ok(Err(RemoteCreateAuthorizationRefusal::MachineOffline));
        };
        let target = SessionLookupScope {
            machine_id: target_machine_id.clone(),
            enrollment_id,
        };
        if !self.is_current(&target).await? {
            return Ok(Err(RemoteCreateAuthorizationRefusal::MachineOffline));
        }
        if !self.owner_may_start(&target, workspace_id).await? {
            return Ok(Err(RemoteCreateAuthorizationRefusal::MachineOwnerNotMember));
        }
        Ok(Ok(target.enrollment_id))
    }
}
