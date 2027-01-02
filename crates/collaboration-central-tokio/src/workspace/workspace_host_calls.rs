use super::{CallFailure, Envelope, OrganizationId, TokioWorkspaceHost};
use central_link_protocol::{FreshCorrelationId, MacCallAddress, MacLinkRpc};
use collaboration_central_core::{MacCallResult, TYPED_LINK_CALL_TIMEOUT, finish_mac_call};
use workspace_ids::MachineId;
impl TokioWorkspaceHost {
    /// Route a registered RPC to the current socket for this organization machine.
    pub async fn call_machine<R: MacLinkRpc>(
        &self,
        organization: &OrganizationId,
        machine: &MachineId,
        request: Envelope<R::Target, R::Request>,
    ) -> MacCallResult<R> {
        let target = request.target.clone();
        let call = R::request(request);
        if matches!(
            call,
            central_link_protocol::MacCall::DeliverEnding(_)
                | central_link_protocol::MacCall::ApprovalNotice(_)
        ) {
            return Err(CallFailure::NeverReached);
        }
        self.call_raw_machine::<R>(organization, machine, &target, call)
            .await
    }

    pub(super) async fn call_raw_machine<R: MacLinkRpc>(
        &self,
        organization: &OrganizationId,
        machine: &MachineId,
        target: &R::Target,
        call: central_link_protocol::MacCall,
    ) -> MacCallResult<R> {
        if matches!(
            call,
            central_link_protocol::MacCall::SessionAdmissionApproved(_)
                | central_link_protocol::MacCall::MachineChangeNotice(_)
        ) {
            return Err(CallFailure::NeverReached);
        }
        let deadline = self.clock.monotonic_now().after(TYPED_LINK_CALL_TIMEOUT);
        let address = MacCallAddress::from(&call);
        let addressed_organization = address.organization_id().unwrap_or(organization);
        if addressed_organization != organization || address.machine_id() != machine {
            return Err(CallFailure::NeverReached);
        }
        let correlation = FreshCorrelationId::mint_at(self.clock.now().unix_millis());
        let pending =
            self.push_registry
                .queue_call(organization, correlation, call, address, deadline)?;
        finish_mac_call::<R>(target, pending.wait(self.clock.as_ref()).await?)
    }
}
