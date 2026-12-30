//! Check the current socket before issuing a capability ticket.
use super::{PersonLinkReply, organization_read_reply, person_call_reply};
use crate::WorkspaceRuntime;
use central_link_protocol::{
    LinkCallRefusal, TypedCallResult, person_link_rpc::IssueMachineCapabilityTicketRpc,
};
use central_person_link::PersonSocketAttachment;
use central_storage::StoreFailure;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// Decides the ticket's grants from the current floors and scopes, then signs it.
    pub(super) async fn handle_ticket_issuance(
        &self,
        connection: &PersonSocketAttachment,
        correlation: central_link_protocol::CorrelationId,
        request: fleet_rpc::Envelope<
            fleet_identity_protocol::OrganizationId,
            central_link_protocol::person_link_rpc::IssueMachineCapabilityTicket,
        >,
    ) -> Result<PersonLinkReply, StoreFailure> {
        if connection.client_type() == central_person_link::PersonClientType::TuiGateway
            && connection.target_machine_id() != Some(&request.body.machine_id)
        {
            return Ok(person_call_reply(
                correlation,
                TypedCallResult::Refused {
                    reason: LinkCallRefusal::NotPermitted,
                },
            ));
        }
        if self.current_person_link_floors(connection).await?.is_none() {
            return Ok(PersonLinkReply::Reconnect);
        }
        let decided = self
            .decide_ticket_on_person_link(connection, &request.body)
            .await;
        let answer = match decided {
            Ok(decided) => Ok(decided.issue().await),
            Err(failure) => Err(failure),
        };
        Ok(organization_read_reply::<IssueMachineCapabilityTicketRpc>(
            correlation,
            request.target,
            answer,
        ))
    }
}
