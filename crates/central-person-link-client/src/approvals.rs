//! Approval arguments and results exposed by the person link.

pub use approval_request_protocol::{
    Answer, ApprovalDecideReply, ApprovalInvalidReason, ApprovalListFilter, ApprovalListReply,
    ApprovalReadReply, ApprovalRequestId, ApprovalSummaryEnding, ApprovalSummaryState, Attachment,
    AttachmentKind, CentralSessionId, DecidedBy, InvalidAnswer, Location, OfferedOption,
    OfferedOptionId, OptionEffect, OptionLifetime, ProposedChange, QuestionAnswer, QuestionField,
    RequestKind, RequestSummary, RequestView, RetainedOptionStorage, ToolInput, ToolKind,
    ToolRequestOffer, TransientOptionStorage,
};
pub use central_link_protocol::LinkCallRefusal;
pub use central_link_protocol::owner_decision_rpc::{OwnerDecisionReply, OwnerDecisionRequest};
pub use central_link_protocol::person_link_rpc::PersonApprovalPageLimit;
pub use workspace_ids::RequestId;
pub use workspace_ids::WorkLogEntryId;

pub use super::person_link_client::{
    ApprovalDecisionOutcome, ApprovalNotSent, OwnerDecisionOutcome,
};
