//! Person-link admission for Organization Owner session reattachment authorization (D111 Option A).
//!
//! Owner-only issuer policy dependency:
//! On the pinned Sign-in source (`switchboard-public.pin-a03-main@99e478a9545dca4ba3661ff58480c9d9ea7fc742`),
//! `packages/sign-in-core/src/better-auth/organization-access-control.ts` grants
//! `approval:decide` (`FleetPermission::DecideApproval`) ONLY to the organization
//! Owner role and grants no permissions to the Member role. Central verifies
//! `FleetPermission::DecideApproval` together with a fresh second factor and
//! exact live person/organization floor guards as the signed Owner witness.

use crate::{OwnerReattachAuthority, WorkspaceRuntime};
use central_link_protocol::session_lifecycle_rpc::AuthorizeSessionReattachmentRpc;
use central_person_link::PersonSocketAttachment;
use central_storage::StoreFailure;
use fleet_identity_protocol::{
    AuthorizeSessionReattachment, AuthorizeSessionReattachmentRefusal as Refusal,
    AuthorizeSessionReattachmentReply as Reply, UnixMillis,
};
use fleet_rpc::CorrelatedRpc;
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use fleet_signin::{
    FleetPermission,
    authorization_floor_store::{organization_guard, person_guard},
    person_proof::{OrganizationFloor, PersonFloor, SECOND_FACTOR_WINDOW_SECONDS},
};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// The caller holds the central turn. The floor guards make the commit fail
    /// if the organization's or owner's standing changed since admission.
    pub(super) async fn authorize_session_reattachment_on_person_link(
        &self,
        connection: &PersonSocketAttachment,
        request: AuthorizeSessionReattachment,
        now: workspace_model::Timestamp,
        organization: &OrganizationFloor,
        person: &PersonFloor,
    ) -> Result<Reply, StoreFailure> {
        if !connection.permits(FleetPermission::DecideApproval) {
            return Ok(Reply::Refused {
                reason: Refusal::NotPermitted {},
            });
        }
        if !connection.has_fresh_second_factor(now.timestamp_millis()) {
            let within_seconds = u32::try_from(SECOND_FACTOR_WINDOW_SECONDS)
                .ok()
                .and_then(std::num::NonZeroU32::new)
                .ok_or(StoreFailure::Unavailable)?;
            return Ok(Reply::Refused {
                reason: Refusal::SecondFactorRequired { within_seconds },
            });
        }
        let valid_until_ms = UnixMillis::try_from(connection.effective_valid_until_ms())
            .map_err(|_| corrupt("person_link.effective_valid_until_ms"))?;
        let organization_id = connection.organization().as_str();
        let floor_guards = vec![
            organization_guard(organization_id, organization)?,
            person_guard(organization_id, connection.person().as_str(), person)?,
        ];
        let owner = OwnerReattachAuthority {
            organization_id: connection.organization().clone(),
            person_id: connection.person().clone(),
            organization_revision: connection.organization_revision(),
            person_revision: connection.person_revision(),
            valid_until_ms,
        };
        let correlation = AuthorizeSessionReattachmentRpc::reply_context(&request);
        let dispatcher = self
            .link_call_dispatcher
            .as_deref()
            .ok_or(StoreFailure::Unavailable)?;
        let reply = dispatcher
            .authorize_session_reattachment(owner, request, floor_guards)
            .await?;
        let checked = AuthorizeSessionReattachmentRpc::check_reply(correlation, reply)
            .map_err(|_| corrupt("actor_session_reattachment_authorizations.reply"))?;
        Ok(AuthorizeSessionReattachmentRpc::into_wire(checked))
    }
}
