//! The socket supplies the person. A stale list row may never control a replacement attachment.
use super::person_wire_codec::{person_wire_record, person_wire_union};
use fleet_identity_protocol::{AttachmentGeneration, OrganizationId};
use fleet_rpc::{IndependentReplyRpc, Rpc};
use workspace_ids::{CentralSessionId, SessionRef, WorkspaceId};

person_wire_record! {
    pub struct PersonSessionTarget {
        pub workspace_id: WorkspaceId,
        pub address: SessionRef,
        pub central_session_id: CentralSessionId,
        pub attachment_generation: AttachmentGeneration,
    }
}

person_wire_union! {
    tag = "result";
    pub enum PersonSessionControlReply {
        Saved { target_notified: bool },
        SessionEnded {},
        SessionNotFound {},
    }
}

pub struct PersonCloseSessionRpc;
impl IndependentReplyRpc for PersonCloseSessionRpc {}
impl Rpc for PersonCloseSessionRpc {
    type Target = OrganizationId;
    type Request = PersonSessionTarget;
    type Reply = PersonSessionControlReply;
}

pub struct PersonReopenSessionRpc;
impl IndependentReplyRpc for PersonReopenSessionRpc {}
impl Rpc for PersonReopenSessionRpc {
    type Target = OrganizationId;
    type Request = PersonSessionTarget;
    type Reply = PersonSessionControlReply;
}
