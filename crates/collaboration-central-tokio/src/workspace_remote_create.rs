//! Native Tokio `RemoteCreateMacTransport` over `MachinePushRegistry`.

use crate::machine_push_registry::MachinePushRegistry;
use central_link_protocol::{
    FreshCorrelationId, MacCallAddress, MacLinkRpc, TypedCallResult,
    session_create_rpc::{CreateSessionTarget, ExecuteCreateSession, ExecuteCreateSessionRpc},
};
use central_link_protocol::{MacCall, MacCallKind, harness_accounts_mac_rpc::HarnessMachineTarget};
use collaboration_central_core::harness_transport::{
    HarnessAnswer, HarnessMacTransport, TargetUnavailable,
};
use collaboration_central_core::{
    REMOTE_CREATE_CALL_TIMEOUT, RemoteCreateExecuteFuture, RemoteCreateLookupFuture,
    RemoteCreateMacTransport, RemoteCreateTransportError, finish_mac_call,
};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{CallFailure, Envelope};
use router_clock::RuntimeClock;
use std::sync::Arc;
use workspace_ids::MachineId;

impl HarnessMacTransport for NativeRemoteCreateTransport {
    fn current(
        &self,
        org: &OrganizationId,
        machine: &MachineId,
        required: Option<MacCallKind>,
    ) -> Result<HarnessMachineTarget, TargetUnavailable> {
        self.registry.harness_target(org, machine, required)
    }
    fn send(
        &self,
        call: MacCall,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = HarnessAnswer> + Send + '_>> {
        Box::pin(async move {
            let address = MacCallAddress::from(&call);
            let org = address
                .organization_id()
                .ok_or(CallFailure::NeverReached)?
                .clone();
            let deadline = self
                .clock
                .monotonic_now()
                .after(collaboration_central_core::TYPED_LINK_CALL_TIMEOUT);
            let correlation = FreshCorrelationId::mint_at(self.clock.now().unix_millis());
            self.registry
                .queue_call(&org, correlation, call, address, deadline)?
                .wait(self.clock.as_ref())
                .await
        })
    }
}

#[derive(Clone)]
pub(crate) struct NativeRemoteCreateTransport {
    registry: MachinePushRegistry,
    clock: Arc<dyn RuntimeClock>,
}

impl NativeRemoteCreateTransport {
    pub(crate) fn new(registry: MachinePushRegistry, clock: Arc<dyn RuntimeClock>) -> Self {
        Self { registry, clock }
    }
}

impl RemoteCreateMacTransport for NativeRemoteCreateTransport {
    fn target_enrollment_for_create<'call>(
        &'call self,
        organization_id: &'call OrganizationId,
        target_machine_id: &'call MachineId,
    ) -> RemoteCreateLookupFuture<'call> {
        Box::pin(async move {
            self.registry
                .target_enrollment_for_create(organization_id, target_machine_id)
        })
    }

    fn execute_create_session<'call>(
        &'call self,
        target: CreateSessionTarget,
        request: ExecuteCreateSession,
    ) -> RemoteCreateExecuteFuture<'call> {
        Box::pin(async move {
            let deadline = self.clock.monotonic_now().after(REMOTE_CREATE_CALL_TIMEOUT);
            let call = ExecuteCreateSessionRpc::request(Envelope {
                target: target.clone(),
                body: request,
            });
            let address = MacCallAddress::from(&call);
            let correlation = FreshCorrelationId::mint_at(self.clock.now().unix_millis());
            let pending = match self.registry.queue_call(
                &target.organization_id,
                correlation,
                call,
                address,
                deadline,
            ) {
                Ok(pending) => pending,
                Err(CallFailure::NeverReached) => {
                    return match self
                        .registry
                        .target_enrollment_for_create(&target.organization_id, &target.machine_id)
                    {
                        Err(error) => Err(error),
                        Ok(_) => Err(RemoteCreateTransportError::MachineOffline),
                    };
                }
                Err(CallFailure::AnswerLost) => {
                    return Err(RemoteCreateTransportError::CallFailed(
                        "createSession enqueue failed: answer lost".to_owned(),
                    ));
                }
            };
            let raw = pending
                .wait(self.clock.as_ref())
                .await
                .map_err(|error| match error {
                    CallFailure::NeverReached => RemoteCreateTransportError::MachineOffline,
                    CallFailure::AnswerLost => RemoteCreateTransportError::CallFailed(
                        "createSession call failed: answer lost".to_owned(),
                    ),
                })?;
            match finish_mac_call::<ExecuteCreateSessionRpc>(&target, raw) {
                Ok(TypedCallResult::Answered { reply }) => Ok(reply.body),
                Ok(TypedCallResult::Refused { reason }) => {
                    Err(RemoteCreateTransportError::CallFailed(format!(
                        "target Mac refused createSession: {reason:?}"
                    )))
                }
                Err(CallFailure::NeverReached) => Err(RemoteCreateTransportError::MachineOffline),
                Err(CallFailure::AnswerLost) => Err(RemoteCreateTransportError::CallFailed(
                    "createSession reply mismatch or answer lost".to_owned(),
                )),
            }
        })
    }
}
