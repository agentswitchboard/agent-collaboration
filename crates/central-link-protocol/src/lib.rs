//! The closed Router–central wire vocabulary, without a runtime or storage driver.
pub mod approval_rpc;
mod central_egress;
mod correlation_id;
#[cfg(any(test, feature = "test-support"))]
pub mod fixture_central_probe;
pub mod keep_warm_rpc;
mod link_close;
mod link_codec;
mod live_topics;
pub use live_topics::{LiveTopic, LiveTopicSet};
mod link_delivery;
mod link_renewal;
mod link_request;
mod link_size;
mod link_typed_calls;
mod mac_call_address;
mod mac_call_capabilities;
mod mac_vocabulary;
mod mac_work_call;
pub mod machine_change_notice_rpc;
pub mod machine_workspaces_rpc;
pub mod mcp_control_plane_rpc;
pub mod message_wait_rpc;
pub mod organization_roster_rpc;
#[cfg(test)]
mod parent_session_rpc_test;
pub mod person_link_rpc;
mod request_status;
pub mod schedule_rpc;
pub mod session_action_approval_rpc;
pub mod session_create_rpc;
pub mod session_lifecycle_rpc;
pub mod session_remote_ops_rpc;
mod socket_direct_mail;
mod socket_mac_call_capabilities;
pub mod ticket_authority_feed;
mod typed_call_correlations;
pub mod wake_rpc;

#[cfg(any(test, feature = "test-support"))]
pub use link_typed_calls::test_calls;
pub use link_typed_calls::{
    CentralCall, CentralCallReply, CentralLinkRpc, LinkCallRefusal, MacCall, MacCallReply,
    MacLinkRpc, TypedCallResult,
};
pub use request_status::{RequestRefusal, RequestStatusAnswer, RequestStatusQuery};
pub use typed_call_correlations::{MAX_PENDING_TYPED_CALLS, TypedCallCorrelations};

pub use central_egress::{CentralEgress, check_central_egress_length, encode_central_egress};
pub use correlation_id::{CorrelationId, FreshCorrelationId};
pub use fleet_identity_protocol::AttachmentGeneration;
pub use link_close::{MachineLinkCloseCode, PersonLinkCloseCode};
pub use link_codec::{DataFrame, LinkFrame, decode_text, encode_text};
pub use link_delivery::{
    DeliveryMessage, DirectOfferBody, DirectOfferMessage, MAX_RECEIPTS, MAX_TIME_LEFT_MS, Receipt,
    ReceiptBatch, ReceiptKind, ReceiptResult, TimeLeft,
};
pub use link_renewal::{
    InvalidMachineToken, MachineTokenText, TokenRenewalRefusal, TokenRenewalResult,
};
pub use link_request::{
    LinkRequest, LinkRequestBatch, MAX_LINK_REQUEST_BATCH_SIZE, ReplyPayload, RequestPayload,
    RequestScope, SessionRequestProof,
};
pub use link_size::{LINK_MAX_EGRESS_TEXT_BYTES, LINK_MAX_TEXT_BYTES, LinkSizeRefusal};
pub use mac_call_address::MacCallAddress;
pub use mac_call_capabilities::{
    DuplicateMacCallKind, HandledMacCalls, MacCallKind, MacCapabilities,
};
pub use mac_vocabulary::{EgressReader, MAC_VOCABULARY_HEADER, MacVocabulary};
pub use mac_work_call::{
    MacReplyExpectation, MacReplyMismatch, MacWorkCall, MacWorkReply, MacWorkRpc, NonMacWorkCall,
    ReconnectCatchUpRpc, WorkLinkEnrollment,
};
pub use machine_change_notice_rpc::{
    MachineChangeNoticeReply, MachineChangeNoticeRequest, MachineChangeNoticeRpc,
    MachineChangeNoticeTarget, MachineChangeTopic,
};
pub use session_action_approval_rpc::{
    SessionAdmissionApproved, SessionAdmissionApprovedReply, SessionAdmissionApprovedRpc,
    SessionAdmissionApprovedTarget,
};
pub use socket_direct_mail::{
    LiveOfferOutcome, NotOffered, SOCKET_DIRECT_MAIL_LIMIT, SocketDirectMailOffers,
};
pub use socket_mac_call_capabilities::{
    DuplicateMacCapabilities, MAX_SOCKET_MAC_CALL_ITEMS, MacCallDeliveryKey, MacCallSkip,
    SocketMacCallState,
};

/// The receiving end of a machine-link frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameDirection {
    ToCentral,
    ToRouter,
}

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("Mac vocabulary {reader} cannot receive this call (requires {required})")]
    VocabularyTooOld { required: u16, reader: u16 },
    #[error("invalid link JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{field} does not match the operation's request-id policy")]
    RequestIdPolicy { field: &'static str },
    #[error("batch must contain 1 to 64 writes with distinct correlation IDs")]
    InvalidBatch,
    #[error("receipts must contain 1 to 64 items")]
    InvalidReceiptBatch,
    #[error("offer does not carry the time left required by its kind")]
    InvalidOffer,
    #[error("frame is not allowed in this direction")]
    WrongDirection,
    #[error("encoded Central link frame exceeds the egress budget ({bytes} bytes)")]
    EgressTooBig { bytes: usize },
    #[error("unregistered typed link call")]
    UnknownTypedCall { correlation_id: CorrelationId },
}
pub mod owner_decision_rpc;
