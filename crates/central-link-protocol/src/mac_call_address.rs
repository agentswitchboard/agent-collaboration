//! Expected receiver and reply for an outbound machine-link call.

use crate::harness_accounts_mac_rpc::HarnessMachineTarget;
use crate::{
    MacCall, MacCallReply, SessionAdmissionApprovedTarget, TypedCallResult,
    approval_rpc::{ApprovalHolderTarget, ApprovalNoticeTarget},
    schedule_rpc::ScheduleRunTarget,
    session_create_rpc::CreateSessionTarget,
};
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use workspace_ids::{MachineId, RouterRunId};

/// The destination comes from the call envelope and stays attached to its waiter.
#[derive(Clone)]
pub enum MacCallAddress {
    ApplyMachineProfilePolicy(HarnessMachineTarget),
    BeginMachineOnboarding(HarnessMachineTarget),
    SubmitMachineOnboardingEnvelope(HarnessMachineTarget),
    CancelMachineOnboarding(HarnessMachineTarget),
    SyncWorkspaceExtensions(HarnessMachineTarget),
    DeliverEnding(ApprovalHolderTarget),
    ApprovalNotice(ApprovalNoticeTarget),
    StartScheduleRun(ScheduleRunTarget),
    ControlSession(CreateSessionTarget),
    PromptSession(CreateSessionTarget),
    StagePromptPart(CreateSessionTarget),
    ReadPromptPart(CreateSessionTarget),
    DeliverRemotePromptOutcome(CreateSessionTarget),
    CreateSession(CreateSessionTarget),
    SessionAdmissionApproved(SessionAdmissionApprovedTarget),
    #[cfg(any(test, feature = "test-support"))]
    MacProbe(MachineId),
}

impl From<&MacCall> for MacCallAddress {
    fn from(call: &MacCall) -> Self {
        match call {
            MacCall::ApplyMachineProfilePolicy(call) => {
                Self::ApplyMachineProfilePolicy(call.target.clone())
            }
            MacCall::BeginMachineOnboarding(call) => {
                Self::BeginMachineOnboarding(call.target.clone())
            }
            MacCall::SubmitMachineOnboardingEnvelope(call) => {
                Self::SubmitMachineOnboardingEnvelope(call.target.clone())
            }
            MacCall::CancelMachineOnboarding(call) => {
                Self::CancelMachineOnboarding(call.target.clone())
            }
            MacCall::SyncWorkspaceExtensions(call) => {
                Self::SyncWorkspaceExtensions(call.target.clone())
            }
            MacCall::DeliverEnding(call) => Self::DeliverEnding(call.target.clone()),
            MacCall::ApprovalNotice(call) => Self::ApprovalNotice(call.target.clone()),
            MacCall::StartScheduleRun(call) => Self::StartScheduleRun(call.target.clone()),
            MacCall::ControlSession(call) => Self::ControlSession(call.target.clone()),
            MacCall::PromptSession(call) => Self::PromptSession(call.target.clone()),
            MacCall::StagePromptPart(call) => Self::StagePromptPart(call.target.clone()),
            MacCall::ReadPromptPart(call) => Self::ReadPromptPart(call.target.clone()),
            MacCall::DeliverRemotePromptOutcome(call) => {
                Self::DeliverRemotePromptOutcome(call.target.clone())
            }
            MacCall::CreateSession(call) => Self::CreateSession(call.target.clone()),
            MacCall::SessionAdmissionApproved(call) => {
                Self::SessionAdmissionApproved(call.target.clone())
            }
            #[cfg(any(test, feature = "test-support"))]
            MacCall::MacProbe(call) => Self::MacProbe(call.target.clone()),
        }
    }
}

impl MacCallAddress {
    pub fn organization_id(&self) -> Option<&OrganizationId> {
        match self {
            Self::ApplyMachineProfilePolicy(target)
            | Self::BeginMachineOnboarding(target)
            | Self::SubmitMachineOnboardingEnvelope(target)
            | Self::CancelMachineOnboarding(target)
            | Self::SyncWorkspaceExtensions(target) => Some(&target.organization_id),
            Self::DeliverEnding(target) => Some(&target.organization_id),
            Self::ApprovalNotice(target) => Some(&target.organization_id),
            Self::StartScheduleRun(target) => Some(&target.organization_id),
            Self::ControlSession(target)
            | Self::PromptSession(target)
            | Self::StagePromptPart(target)
            | Self::ReadPromptPart(target)
            | Self::DeliverRemotePromptOutcome(target)
            | Self::CreateSession(target) => Some(&target.organization_id),
            Self::SessionAdmissionApproved(target) => Some(&target.organization_id),
            #[cfg(any(test, feature = "test-support"))]
            Self::MacProbe(_) => None,
        }
    }

    pub fn machine_id(&self) -> &MachineId {
        match self {
            Self::ApplyMachineProfilePolicy(target)
            | Self::BeginMachineOnboarding(target)
            | Self::SubmitMachineOnboardingEnvelope(target)
            | Self::CancelMachineOnboarding(target)
            | Self::SyncWorkspaceExtensions(target) => &target.machine_id,
            Self::DeliverEnding(target) => &target.machine_id,
            Self::ApprovalNotice(target) => &target.machine_id,
            Self::StartScheduleRun(target) => &target.machine_id,
            Self::ControlSession(target)
            | Self::PromptSession(target)
            | Self::StagePromptPart(target)
            | Self::ReadPromptPart(target)
            | Self::DeliverRemotePromptOutcome(target)
            | Self::CreateSession(target) => &target.machine_id,
            Self::SessionAdmissionApproved(target) => &target.machine_id,
            #[cfg(any(test, feature = "test-support"))]
            Self::MacProbe(machine_id) => machine_id,
        }
    }

    /// Check the target fields owned by the Mac link: this machine and, for an
    /// ending, the Router run registered on this connection.
    #[must_use]
    pub fn matches_mac_and_run(&self, machine: &MachineId, run: &RouterRunId) -> bool {
        if self.machine_id() != machine {
            return false;
        }
        match self {
            Self::ApplyMachineProfilePolicy(target)
            | Self::BeginMachineOnboarding(target)
            | Self::SubmitMachineOnboardingEnvelope(target)
            | Self::CancelMachineOnboarding(target)
            | Self::SyncWorkspaceExtensions(target) => &target.router_run_id == run,
            Self::DeliverEnding(target) => &target.router_run == run,
            Self::ApprovalNotice(_)
            | Self::StartScheduleRun(_)
            | Self::ControlSession(_)
            | Self::PromptSession(_)
            | Self::StagePromptPart(_)
            | Self::ReadPromptPart(_)
            | Self::DeliverRemotePromptOutcome(_)
            | Self::CreateSession(_)
            | Self::SessionAdmissionApproved(_) => true,
            #[cfg(any(test, feature = "test-support"))]
            Self::MacProbe(_) => true,
        }
    }

    /// Revalidate this address against the current physical socket before writing.
    pub fn permits(
        &self,
        organization: &OrganizationId,
        machine: &MachineId,
        enrollment: &EnrollmentId,
        run: Option<&RouterRunId>,
    ) -> bool {
        match self {
            Self::ApplyMachineProfilePolicy(target)
            | Self::BeginMachineOnboarding(target)
            | Self::SubmitMachineOnboardingEnvelope(target)
            | Self::CancelMachineOnboarding(target)
            | Self::SyncWorkspaceExtensions(target) => {
                &target.organization_id == organization
                    && &target.machine_id == machine
                    && &target.enrollment_id == enrollment
                    && run == Some(&target.router_run_id)
            }
            Self::DeliverEnding(target) => {
                &target.organization_id == organization
                    && &target.machine_id == machine
                    && &target.enrollment_id == enrollment
                    && run == Some(&target.router_run)
            }
            #[cfg(any(test, feature = "test-support"))]
            Self::MacProbe(target) => target == machine,
            Self::StartScheduleRun(target) => {
                &target.organization_id == organization && &target.machine_id == machine
            }
            Self::ApprovalNotice(target) => {
                &target.organization_id == organization
                    && &target.machine_id == machine
                    && &target.enrollment_id == enrollment
            }
            Self::ControlSession(target)
            | Self::PromptSession(target)
            | Self::StagePromptPart(target)
            | Self::ReadPromptPart(target)
            | Self::DeliverRemotePromptOutcome(target)
            | Self::CreateSession(target) => {
                &target.organization_id == organization
                    && &target.machine_id == machine
                    && &target.enrollment_id == enrollment
            }
            Self::SessionAdmissionApproved(target) => {
                &target.organization_id == organization
                    && &target.machine_id == machine
                    && &target.enrollment_id == enrollment
            }
        }
    }

    /// Link refusals identify the attempt by correlation and the owning socket.
    /// Service answers must also match the call marker and exact address.
    pub fn matches_reply(&self, result: &TypedCallResult<MacCallReply>) -> bool {
        let TypedCallResult::Answered { reply } = result else {
            return true;
        };
        match reply {
            MacCallReply::ApplyMachineProfilePolicy(envelope) => {
                matches!(self, Self::ApplyMachineProfilePolicy(expected) if &envelope.target == expected)
            }
            MacCallReply::BeginMachineOnboarding(envelope) => {
                matches!(self, Self::BeginMachineOnboarding(expected) if &envelope.target == expected)
            }
            MacCallReply::SubmitMachineOnboardingEnvelope(envelope) => {
                matches!(self, Self::SubmitMachineOnboardingEnvelope(expected) if &envelope.target == expected)
            }
            MacCallReply::CancelMachineOnboarding(envelope) => {
                matches!(self, Self::CancelMachineOnboarding(expected) if &envelope.target == expected)
            }
            MacCallReply::SyncWorkspaceExtensions(envelope) => {
                matches!(self, Self::SyncWorkspaceExtensions(expected) if &envelope.target == expected)
            }
            MacCallReply::DeliverEnding(envelope) => {
                matches!(self, Self::DeliverEnding(expected) if &envelope.target == expected)
            }
            MacCallReply::ApprovalNotice(envelope) => {
                matches!(self, Self::ApprovalNotice(expected) if &envelope.target == expected)
            }
            MacCallReply::StartScheduleRun(envelope) => {
                matches!(self, Self::StartScheduleRun(expected) if &envelope.target == expected)
            }
            MacCallReply::ControlSession(envelope) => {
                matches!(self, Self::ControlSession(expected) if &envelope.target == expected)
            }
            MacCallReply::PromptSession(envelope) => {
                matches!(self, Self::PromptSession(expected) if &envelope.target == expected)
            }
            MacCallReply::StagePromptPart(envelope) => {
                matches!(self, Self::StagePromptPart(expected) if &envelope.target == expected)
            }
            MacCallReply::ReadPromptPart(envelope) => {
                matches!(self, Self::ReadPromptPart(expected) if &envelope.target == expected)
            }
            MacCallReply::DeliverRemotePromptOutcome(envelope) => {
                matches!(self, Self::DeliverRemotePromptOutcome(expected) if &envelope.target == expected)
            }
            MacCallReply::CreateSession(envelope) => {
                matches!(self, Self::CreateSession(expected) if &envelope.target == expected)
            }
            MacCallReply::SessionAdmissionApproved(envelope) => {
                matches!(self, Self::SessionAdmissionApproved(expected) if &envelope.target == expected)
            }
            #[cfg(any(test, feature = "test-support"))]
            MacCallReply::MacProbe(envelope) => {
                matches!(self, Self::MacProbe(expected) if &envelope.target == expected)
            }
        }
    }
}
