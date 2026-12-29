use crate::{ReadContractVersion, object_reader::wire_object};
pub use switchboard_session_payloads::side_question::{
    SideQuestionAction, SideQuestionFailureReason, SideQuestionRefusalReason, SideQuestionReply,
};
use workspace_ids::{RequestId, SessionReadAddress};

wire_object! {
    pub struct SideQuestionRequest {
        pub read_version: ReadContractVersion,
        pub address: SessionReadAddress,
        pub request_id: RequestId,
        pub question: String,
    }
}

wire_object! {
    pub struct SideQuestionCancelRequest {
        pub read_version: ReadContractVersion,
        pub address: SessionReadAddress,
        pub request_id: RequestId,
    }
}

wire_object! {
    pub struct SideQuestionStatusRequest {
        pub read_version: ReadContractVersion,
        pub address: SessionReadAddress,
        pub request_id: RequestId,
    }
}

pub type SideQuestionResponse = crate::session_client::ClientReply<SideQuestionReply>;
