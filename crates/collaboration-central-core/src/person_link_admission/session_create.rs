//! Signed-in Owner intake for `CentralCall::CreateSession` on the Person WebSocket.
//!
//! The witness is the Owner-only `JoinAnyWorkspace` (`workspace-collaboration/DEL-04`);
//! the dispatcher then requires an active membership with `UseMachines` in the
//! requested workspace and binds it into the create grant. An Owner who is not
//! such a member is refused `NotPermitted`, like any caller without the witness.
//!
//! Holds no organization turn while awaiting `CallMac(CreateSession)`, so the target
//! Mac's `RegisterFleetSession` callback can enter Central without deadlock. After the
//! target registers, the reply is handed off on a fresh read only if the caller still
//! stands (`data-and-access-spec` DA-R5): a stale Person link reconnects, and a membership
//! removed, or removed and re-added, since the grant was minted is refused `NotPermitted`.
//! The registered session stays committed either way.

use central_link_protocol::{
    CentralLinkRpc, CorrelationId, LinkCallRefusal, TypedCallResult,
    session_create_rpc::{CreateRemoteSessionReply, CreateRemoteSessionRequest, CreateSessionRpc},
};
use central_person_link::PersonSocketAttachment;
use central_storage::StoreFailure;
use fleet_identity_protocol::{OrganizationId, UnixMillis};
use fleet_rpc::Envelope;
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use fleet_signin::FleetPermission;
use workspace_model::workspace_membership::WorkspacePermission;

use crate::workspace_governance_store::workspace_access::active_generation_granting;
use crate::{
    OwnerCreateAuthority, PersonCreateSessionOutcome, PersonCreatedSession, WorkspaceRuntime,
};

use super::{PersonLinkReply, person_call_reply};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn handle_person_create_session(
        &self,
        connection: &PersonSocketAttachment,
        correlation: CorrelationId,
        request: Envelope<OrganizationId, CreateRemoteSessionRequest>,
    ) -> Result<PersonLinkReply, StoreFailure> {
        let not_permitted = || {
            Ok(person_call_reply(
                correlation.clone(),
                TypedCallResult::Refused {
                    reason: LinkCallRefusal::NotPermitted,
                },
            ))
        };
        // Verify live Person link floors from one read; no organization turn is
        // held, so `CallMac(CreateSession)` never waits behind one.
        if self.current_person_link_floors(connection).await?.is_none() {
            return Ok(PersonLinkReply::Reconnect);
        }
        let now = self.execution.now()?;
        if !connection.is_current(now.timestamp_millis()) {
            return Ok(PersonLinkReply::Reconnect);
        }
        if (connection.client_type() == central_person_link::PersonClientType::TuiGateway
            && connection.target_machine_id() != Some(&request.body.target_machine_id))
            || request.target != *connection.organization()
            || !connection.client_type().allows_approval()
            || !connection.permits(FleetPermission::JoinAnyWorkspace)
        {
            return not_permitted();
        }
        let authority = OwnerCreateAuthority {
            person_id: connection.person().clone(),
            organization_revision: connection.organization_revision(),
            person_revision: connection.person_revision(),
            valid_until_ms: UnixMillis::try_from(connection.effective_valid_until_ms())
                .map_err(|_| corrupt("person_link.effective_valid_until_ms"))?,
        };

        let Some(dispatcher) = self.link_call_dispatcher.as_deref() else {
            return Ok(person_call_reply(
                correlation,
                TypedCallResult::Refused {
                    reason: LinkCallRefusal::UnknownCall,
                },
            ));
        };
        let body = match dispatcher
            .dispatch_person_create_session(&request.target, authority, request.body)
            .await
        {
            Ok(PersonCreateSessionOutcome::Created(created)) => {
                match self.hand_off_created_session(connection, created).await? {
                    CreatedHandoff::Disclose(body) => body,
                    CreatedHandoff::Reconnect => return Ok(PersonLinkReply::Reconnect),
                    CreatedHandoff::NotPermitted => return not_permitted(),
                }
            }
            Ok(PersonCreateSessionOutcome::Refused(reason)) => {
                CreateRemoteSessionReply::Refused { reason }
            }
            Ok(PersonCreateSessionOutcome::NotPermitted) => return not_permitted(),
            Err(StoreFailure::AnswerLost) => return Err(StoreFailure::AnswerLost),
            Err(_) => {
                return Ok(person_call_reply(
                    correlation,
                    TypedCallResult::Refused {
                        reason: LinkCallRefusal::CentralFault,
                    },
                ));
            }
        };
        Ok(person_call_reply(
            correlation,
            TypedCallResult::Answered {
                reply: CreateSessionRpc::reply(Envelope {
                    target: request.target,
                    body,
                }),
            },
        ))
    }

    /// DA-R5 final handoff: on a fresh read, the caller's Person link must
    /// still be current and the exact membership incarnation the grant was
    /// minted under must still be active with `UseMachines`.
    async fn hand_off_created_session(
        &self,
        connection: &PersonSocketAttachment,
        created: PersonCreatedSession,
    ) -> Result<CreatedHandoff, StoreFailure> {
        if self.current_person_link_floors(connection).await?.is_none() {
            return Ok(CreatedHandoff::Reconnect);
        }
        let current = active_generation_granting(
            self.execution.statement_host(),
            connection.organization().as_str(),
            &created.workspace_id,
            connection.person(),
            WorkspacePermission::UseMachines,
        )
        .await?;
        if current != Some(created.membership_generation) {
            return Ok(CreatedHandoff::NotPermitted);
        }
        Ok(CreatedHandoff::Disclose(created.into_reply()))
    }
}

/// What the final handoff lets the caller learn about a registered session.
enum CreatedHandoff {
    Disclose(CreateRemoteSessionReply),
    /// The Person link no longer stands; it reconnects and learns nothing.
    Reconnect,
    /// The membership the grant was minted under is gone or replaced.
    NotPermitted,
}
