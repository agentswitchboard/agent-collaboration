//! Authorize the caller on both sides of a saved-state change. The owning Mac
//! reads Central while synchronizing, so no organization turn spans its call.
use super::{PersonLinkReply, person_call_reply};
use crate::{
    AdmittedPersonSessionControl, WorkspaceRuntime,
    workspace_governance_store::workspace_access::active_generation_granting,
};
use central_link_protocol::{
    CorrelationId, LinkCallRefusal, TypedCallResult, person_link_rpc::PersonSessionTarget,
    session_remote_ops_rpc::RemoteSessionAction,
};
use central_person_link::PersonSocketAttachment;
use central_storage::StoreFailure;
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_signin::authorization_floor_store::{organization_guard, person_guard};
use workspace_model::workspace_membership::WorkspacePermission;

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn handle_person_session_control(
        &self,
        connection: &PersonSocketAttachment,
        correlation: CorrelationId,
        request: Envelope<OrganizationId, PersonSessionTarget>,
        action: RemoteSessionAction,
    ) -> Result<PersonLinkReply, StoreFailure> {
        let denied = || {
            Ok(person_call_reply(
                correlation.clone(),
                TypedCallResult::Refused {
                    reason: LinkCallRefusal::NotPermitted,
                },
            ))
        };
        let Some((organization, person)) = self.current_person_link_floors(connection).await?
        else {
            return Ok(PersonLinkReply::Reconnect);
        };
        let org = connection.organization().as_str();
        let workspace = request.body.workspace_id.clone();
        let generation = || {
            active_generation_granting(
                self.execution.statement_host(),
                org,
                &workspace,
                connection.person(),
                WorkspacePermission::DriveSessions,
            )
        };
        let Some(membership) = generation().await? else {
            return denied();
        };
        let dispatcher = self
            .link_call_dispatcher
            .as_deref()
            .ok_or(StoreFailure::Unavailable)?;
        let result = dispatcher
            .dispatch_person_session_control(AdmittedPersonSessionControl {
                connection: connection.clone(),
                floor_guards: vec![
                    organization_guard(org, &organization)?,
                    person_guard(org, connection.person().as_str(), &person)?,
                ],
                membership,
                target: request.body,
                action,
            })
            .await?;
        if self.current_person_link_floors(connection).await?.is_none()
            || generation().await? != Some(membership)
        {
            // The write may have landed. A refusal or an automatic replay would be misleading.
            return Err(StoreFailure::AnswerLost);
        }
        Ok(person_call_reply(correlation, result))
    }
}
