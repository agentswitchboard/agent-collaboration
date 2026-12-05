//! Expected receiver and reply for an outbound machine-link call.

use crate::{
    MacCall, MacCallReply, TypedCallResult,
    approval_rpc::{ApprovalHolderTarget, ApprovalNoticeTarget},
    schedule_rpc::ScheduleRunTarget,
    session_create_rpc::CreateSessionTarget,
};
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use workspace_ids::{MachineId, RouterRunId};

/// The destination comes from the call envelope and stays attached to its waiter.
#[derive(Clone)]
pub enum MacCallAddress {
    DeliverEnding(ApprovalHolderTarget),
    ApprovalNotice(ApprovalNoticeTarget),
    StartScheduleRun(ScheduleRunTarget),
    CreateSession(CreateSessionTarget),
    #[cfg(any(test, feature = "test-support"))]
    MacProbe(MachineId),
}

impl From<&MacCall> for MacCallAddress {
    fn from(call: &MacCall) -> Self {
        match call {
            MacCall::DeliverEnding(call) => Self::DeliverEnding(call.target.clone()),
            MacCall::ApprovalNotice(call) => Self::ApprovalNotice(call.target.clone()),
            MacCall::StartScheduleRun(call) => Self::StartScheduleRun(call.target.clone()),
            MacCall::CreateSession(call) => Self::CreateSession(call.target.clone()),
            #[cfg(any(test, feature = "test-support"))]
            MacCall::MacProbe(call) => Self::MacProbe(call.target.clone()),
        }
    }
}

impl MacCallAddress {
    pub fn organization_id(&self) -> Option<&OrganizationId> {
        match self {
            Self::DeliverEnding(target) => Some(&target.organization_id),
            Self::ApprovalNotice(target) => Some(&target.organization_id),
            Self::StartScheduleRun(target) => Some(&target.organization_id),
            Self::CreateSession(target) => Some(&target.organization_id),
            #[cfg(any(test, feature = "test-support"))]
            Self::MacProbe(_) => None,
        }
    }

    pub fn machine_id(&self) -> &MachineId {
        match self {
            Self::DeliverEnding(target) => &target.machine_id,
            Self::ApprovalNotice(target) => &target.machine_id,
            Self::StartScheduleRun(target) => &target.machine_id,
            Self::CreateSession(target) => &target.machine_id,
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
            Self::DeliverEnding(target) => &target.router_run == run,
            Self::ApprovalNotice(_) | Self::StartScheduleRun(_) | Self::CreateSession(_) => true,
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
            Self::CreateSession(target) => {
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
        match (self, reply) {
            (Self::DeliverEnding(expected), MacCallReply::DeliverEnding(envelope)) => {
                &envelope.target == expected
            }
            (Self::ApprovalNotice(expected), MacCallReply::ApprovalNotice(envelope)) => {
                &envelope.target == expected
            }
            (Self::StartScheduleRun(expected), MacCallReply::StartScheduleRun(envelope)) => {
                &envelope.target == expected
            }
            (Self::CreateSession(expected), MacCallReply::CreateSession(envelope)) => {
                &envelope.target == expected
            }
            (
                Self::ApprovalNotice(_) | Self::StartScheduleRun(_) | Self::CreateSession(_),
                MacCallReply::DeliverEnding(_),
            )
            | (
                Self::DeliverEnding(_) | Self::StartScheduleRun(_) | Self::CreateSession(_),
                MacCallReply::ApprovalNotice(_),
            )
            | (
                Self::DeliverEnding(_) | Self::ApprovalNotice(_) | Self::CreateSession(_),
                MacCallReply::StartScheduleRun(_),
            )
            | (
                Self::DeliverEnding(_) | Self::ApprovalNotice(_) | Self::StartScheduleRun(_),
                MacCallReply::CreateSession(_),
            ) => false,
            #[cfg(any(test, feature = "test-support"))]
            (Self::MacProbe(expected), MacCallReply::MacProbe(envelope)) => {
                &envelope.target == expected
            }
            #[cfg(any(test, feature = "test-support"))]
            (Self::MacProbe(_), MacCallReply::DeliverEnding(_))
            | (Self::MacProbe(_), MacCallReply::ApprovalNotice(_))
            | (Self::MacProbe(_), MacCallReply::StartScheduleRun(_))
            | (Self::MacProbe(_), MacCallReply::CreateSession(_))
            | (
                Self::DeliverEnding(_)
                | Self::ApprovalNotice(_)
                | Self::StartScheduleRun(_)
                | Self::CreateSession(_),
                MacCallReply::MacProbe(_),
            ) => false,
        }
    }
}
