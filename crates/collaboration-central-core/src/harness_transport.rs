//! The physical machine link owns its current run and capability announcement.
use central_link_protocol::{
    MacCall, MacCallKind, MacCallReply, TypedCallResult,
    harness_accounts_mac_rpc::HarnessMachineTarget,
};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::CallFailure;
use std::{future::Future, pin::Pin};
use workspace_ids::MachineId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetUnavailable {
    Offline,
    Unsupported,
}

pub type HarnessAnswer = Result<TypedCallResult<MacCallReply>, CallFailure>;
pub trait HarnessMacTransport: Send + Sync {
    fn current(
        &self,
        org: &OrganizationId,
        machine: &MachineId,
        required: Option<MacCallKind>,
    ) -> Result<HarnessMachineTarget, TargetUnavailable>;
    fn send(&self, call: MacCall) -> Pin<Box<dyn Future<Output = HarnessAnswer> + Send + '_>>;
}
