//! Only the signed-in person can confirm deletion of one workspace entry's text.
use super::person_wire_codec::{person_wire_record, person_wire_union};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Rpc;
use workspace_ids::{WorkLogEntryId, WorkspaceId};

person_wire_record! {
    pub struct PersonDeleteWorkLogText {
        pub workspace_id: WorkspaceId,
        pub entry_id: WorkLogEntryId,
        pub confirm_permanent_delete: bool,
    }
}

person_wire_union! {
    tag = "result";
    pub enum PersonDeleteWorkLogTextReply {
        Deleted { entry_id: WorkLogEntryId },
        NotFound {},
        InvalidInput {},
    }
}

pub struct PersonDeleteWorkLogTextRpc;
impl Rpc for PersonDeleteWorkLogTextRpc {
    type Target = OrganizationId;
    type Request = PersonDeleteWorkLogText;
    type Reply = PersonDeleteWorkLogTextReply;
}
