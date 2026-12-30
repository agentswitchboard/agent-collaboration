//! A committed change invites the enrolled Mac to re-read authoritative state.
use crate::person_link_rpc::person_wire_codec::{person_wire_record, person_wire_union};
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use fleet_rpc::{Envelope, IndependentReplyRpc, Rpc};
use workspace_ids::{CentralSessionId, MachineId, SessionApprovalId, WakeId, WorkspaceId};

person_wire_record! {
    pub struct MachineChangeNoticeTarget {
        pub organization_id: OrganizationId,
        pub machine_id: MachineId,
        pub enrollment_id: EnrollmentId,
    }
}

person_wire_record! {
    pub struct MachineChangeNoticeRequest {
        pub topic: MachineChangeTopic,
    }
}

person_wire_union! {
    tag = "kind";
    pub enum MachineChangeTopic {
        KeepWarmPolicy {
            #[serde(default, skip_serializing_if = "Option::is_none")]
            workspace_id: Option<WorkspaceId>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            session_id: Option<CentralSessionId>,
        },
        SessionApprovalChanged { approval_id: SessionApprovalId },
        WakeChanged {
            #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), specta(type = String))]
            wake_id: WakeId,
        },
        SessionControlChanged {
            #[serde(default, skip_serializing_if = "Option::is_none")]
            session_id: Option<CentralSessionId>,
        },
    }
}

person_wire_union! {
    tag = "kind";
    pub enum MachineChangeNoticeReply {
        Received {},
    }
}

pub struct MachineChangeNoticeRpc;

impl IndependentReplyRpc for MachineChangeNoticeRpc {}

impl Rpc for MachineChangeNoticeRpc {
    type Target = MachineChangeNoticeTarget;
    type Request = MachineChangeNoticeRequest;
    type Reply = MachineChangeNoticeReply;
}

impl crate::MacCallReply {
    pub fn machine_change_notice(
        target: MachineChangeNoticeTarget,
        body: MachineChangeNoticeReply,
    ) -> Self {
        Self::MachineChangeNotice(Envelope { target, body })
    }
}

#[cfg(test)]
#[path = "machine_change_notice_rpc_test.rs"]
mod tests;
