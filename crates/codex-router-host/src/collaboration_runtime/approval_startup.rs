//! Pure Host startup composition for Mac approval custody (R004: construction and injection only).

use std::sync::Arc;

use acp_client_runtime::approval_bridge::{AcpApprovalCustodyAttachment, AcpApprovalHarness};
use collaboration_protocol::SessionRef;
use router_clock::RuntimeClock;
use switchboard_approval_custody::{
    ApprovalCustodyLinkCallbacks, ApprovalCustodyService, ClockApprovalIdMint,
};
use switchboard_approval_ports::{
    ApprovalCustodyPort, SessionBindingCustodyPort, SessionOwnerApprovalValues,
    approval_value_builders,
};
use switchboard_message_system::{ApprovalLinkBridge, WorkLinkEnrollment};
use switchboard_session_registration::ApprovalSessionRecord;

/// Composed handles handed once at startup to the message system and provider supervisor.
pub(in crate::collaboration_runtime) struct ComposedApprovalCore {
    pub(in crate::collaboration_runtime) link_bridge: ApprovalLinkBridge,
    pub(in crate::collaboration_runtime) acp_attachment: AcpApprovalCustodyAttachment,
    pub(in crate::collaboration_runtime) session_binding_port:
        Arc<dyn SessionBindingCustodyPort<ManagedAssociation = SessionRef> + Send + Sync>,
    pub(in crate::collaboration_runtime) owner_values: Arc<SessionOwnerApprovalValues>,
}

/// Constructs Mac approval custody, splitting builder tokens exclusively to their owners.
pub(in crate::collaboration_runtime) fn compose_approval_core(
    clock: Arc<dyn RuntimeClock>,
    session_record: ApprovalSessionRecord,
) -> ComposedApprovalCore {
    let (harness_values, custody_values, owner_values) = approval_value_builders();
    let harness_values = Arc::new(harness_values);
    let harness = Arc::new(AcpApprovalHarness::new(Arc::clone(&harness_values)));
    let link_bridge = ApprovalLinkBridge::new(Arc::clone(&clock));
    let id_mint = ClockApprovalIdMint::new(Arc::clone(&clock));

    let custody = Arc::new(ApprovalCustodyService::new_awaiting_authority(
        custody_values,
        (*harness).clone(),
        link_bridge.clone(),
        session_record,
        id_mint,
    ));
    let link_callbacks: Arc<dyn ApprovalCustodyLinkCallbacks<WorkLinkEnrollment, u64>> =
        custody.clone();
    link_bridge.attach_callbacks(link_callbacks);

    let custody_port: Arc<dyn ApprovalCustodyPort + Send + Sync> = custody.clone();
    let acp_attachment =
        AcpApprovalCustodyAttachment::new(custody_port, harness, harness_values, clock);

    ComposedApprovalCore {
        link_bridge,
        acp_attachment,
        session_binding_port: custody,
        owner_values: Arc::new(owner_values),
    }
}
