//! Web-only owner route. The custody store owns the write turn, including replay.
use super::{PersonLinkReply, committed_write_reply, person_call_reply};
use crate::{
    WorkspaceRuntime,
    kek_ledger::KekLedgerError,
    organization_request_replay::digest,
    ticket_authority_feed::TicketCustodyPort,
    ticket_key_custody::TicketKeyCustodyError as Error,
    ticket_key_custody_owner_ops::{
        OwnerKeyCallContext, OwnerKeyOutcome, OwnerKeyResult, TICKET_KEY_CUSTODY_PERMISSION,
    },
    ticket_key_envelope::EnvelopeCustodyError,
};
use central_link_protocol::{
    CorrelationId, LinkCallRefusal, TypedCallResult,
    person_link_rpc::{
        KeyCustodyUnavailableReason as Reason, OrganizationTicketSigningKeysRefusal as Refusal,
        OrganizationTicketSigningKeysReply as Reply,
        OrganizationTicketSigningKeysRequest as Request, OrganizationTicketSigningKeysRpc,
    },
};
use central_person_link::{PersonClientType, PersonSocketAttachment};
use central_storage::StoreFailure;
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_signin::person_proof::{
    OrganizationFloor, PersonFloor, TICKET_KEY_LIFECYCLE_FRESH_PASSKEY_WINDOW_SECONDS as WINDOW,
};

fn unavailable(reason: Reason) -> Reply {
    Reply::Refused {
        reason: Refusal::KeyCustodyUnavailable { reason },
    }
}
fn map_failure(error: Error) -> Result<Reply, StoreFailure> {
    match error {
        Error::Store { failure } => Err(failure),
        Error::Ledger {
            error: KekLedgerError::StaleKekWriter { .. },
        }
        | Error::StaleKekWriter { .. } => Ok(unavailable(Reason::StaleKekWriter)),
        Error::Ledger { .. } => Ok(unavailable(Reason::LedgerUnavailable)),
        Error::Custody {
            error: EnvelopeCustodyError::KekUnavailable,
            ..
        } => Ok(unavailable(Reason::KekUnavailable)),
        Error::Custody { .. } => Ok(unavailable(Reason::CryptoFailure)),
        _ => Err(StoreFailure::Unavailable),
    }
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn handle_owner_keys(
        &self,
        connection: &PersonSocketAttachment,
        correlation: CorrelationId,
        request: Envelope<OrganizationId, Request>,
    ) -> Result<PersonLinkReply, StoreFailure> {
        if connection.client_type() != PersonClientType::Web
            || &request.target != connection.organization()
        {
            return Ok(person_call_reply(
                correlation,
                TypedCallResult::Refused {
                    reason: LinkCallRefusal::NotPermitted,
                },
            ));
        }
        let Some((org, person)) = self.current_person_link_floors(connection).await? else {
            return Ok(PersonLinkReply::Reconnect);
        };
        let answer = if !connection.permits(TICKET_KEY_CUSTODY_PERMISSION) {
            Ok(Reply::Refused {
                reason: Refusal::NotPermitted {},
            })
        } else if let Some(port) = self.ticket_custody.as_deref() {
            match self
                .owner_key_call(port, connection, org, person, request.body)
                .await
            {
                Ok(OwnerKeyOutcome::FloorStale) => return Ok(PersonLinkReply::Reconnect),
                Ok(OwnerKeyOutcome::Replied(reply)) => Ok(*reply),
                Err(error) => map_failure(error),
            }
        } else {
            Ok(unavailable(Reason::KekUnavailable))
        };
        committed_write_reply::<OrganizationTicketSigningKeysRpc>(
            correlation,
            request.target,
            answer.map(Box::new),
        )
    }

    async fn owner_key_call(
        &self,
        port: &dyn TicketCustodyPort,
        connection: &PersonSocketAttachment,
        organization_floor: OrganizationFloor,
        person_floor: PersonFloor,
        body: Request,
    ) -> OwnerKeyResult {
        let operation_id = match &body {
            Request::List {} => return port.list_owner_keys().await,
            Request::Stage { operation_id }
            | Request::Activate { operation_id, .. }
            | Request::Retire { operation_id, .. }
            | Request::Revoke { operation_id, .. } => operation_id.clone(),
        };
        let now = self.execution.now()?;
        let ctx = OwnerKeyCallContext {
            organization_floor,
            person_floor,
            actor_person_id: connection.person().clone(),
            actor_plan: self
                .plan_verified_person_actor(connection.person(), now)
                .await?,
            operation_id,
            payload_digest: digest(&("organizationTicketSigningKeys", &body))?,
            fresh_passkey_verified: connection
                .has_fresh_passkey_step_up(now.timestamp_millis(), WINDOW),
            factor_ms: connection
                .second_factor()
                .and_then(|f| f.at.0.checked_mul(1000)),
            valid_until_ms: connection.effective_valid_until_ms(),
        };
        #[cfg(feature = "test-support")]
        self.execution
            .pause_points()
            .reached_central(fleet_runtime::PausePoint::AfterSignInSample)
            .await;
        match body {
            Request::List {} => port.list_owner_keys().await,
            Request::Stage { .. } => port.owner_stage_key(ctx).await,
            Request::Activate { kid, .. } => port.owner_activate_key(ctx, kid).await,
            Request::Retire { kid, .. } => port.owner_retire_key(ctx, kid).await,
            Request::Revoke { kid, .. } => port.owner_revoke_key(ctx, kid).await,
        }
    }
}
