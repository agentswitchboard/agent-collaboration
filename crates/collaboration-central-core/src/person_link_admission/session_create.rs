//! Signed-in Owner intake for `CentralCall::CreateSession` on the Person WebSocket.
//!
//! Releases Central's organization turn before awaiting `CallMac(CreateSession)` so the target
//! Mac's `RegisterFleetSession` callback can enter Central without deadlock.

use central_link_protocol::{
    CentralLinkRpc, CorrelationId, LinkCallRefusal, TypedCallResult,
    session_create_rpc::{CreateRemoteSessionRequest, CreateSessionRpc},
};
use central_person_link::PersonSocketAttachment;
use central_storage::StoreFailure;
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_signin::FleetPermission;

use crate::WorkspaceRuntime;

use super::{PersonLinkReply, person_call_reply};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn handle_person_create_session(
        &self,
        connection: &PersonSocketAttachment,
        correlation: CorrelationId,
        request: Envelope<OrganizationId, CreateRemoteSessionRequest>,
    ) -> Result<PersonLinkReply, StoreFailure> {
        // Verify live Person link floors under a brief turn, then drop the turn before
        // dispatching `CallMac(CreateSession)` to the target Mac.
        let turn = self.execution.take_central_turn().await;
        if self.current_person_link_floors(connection).await?.is_none() {
            return Ok(PersonLinkReply::Reconnect);
        }
        let now = self.execution.now()?;
        if !connection.is_current(now.timestamp_millis()) {
            return Ok(PersonLinkReply::Reconnect);
        }
        if request.target != *connection.organization()
            || !connection.client_type().allows_approval()
            || !connection.permits(FleetPermission::DecideApproval)
        {
            return Ok(person_call_reply(
                correlation,
                TypedCallResult::Refused {
                    reason: LinkCallRefusal::NotPermitted,
                },
            ));
        }
        drop(turn);

        let Some(dispatcher) = self.link_call_dispatcher.as_deref() else {
            return Ok(person_call_reply(
                correlation,
                TypedCallResult::Refused {
                    reason: LinkCallRefusal::UnknownCall,
                },
            ));
        };
        let result = match dispatcher
            .dispatch_person_create_session(&request.target, request.body)
            .await
        {
            Ok(body) => TypedCallResult::Answered {
                reply: CreateSessionRpc::reply(Envelope {
                    target: request.target,
                    body,
                }),
            },
            Err(StoreFailure::AnswerLost) => return Err(StoreFailure::AnswerLost),
            Err(_) => TypedCallResult::Refused {
                reason: LinkCallRefusal::CentralFault,
            },
        };
        Ok(person_call_reply(correlation, result))
    }
}
