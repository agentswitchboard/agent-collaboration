//! Shared approval request shapes. Central owns admission, lifecycle and delivery debt.

mod answer_validation;
mod approval_answers;
mod approval_digests;
mod approval_endings;
mod approval_holder_endings;
#[path = "approval_leases/target_kind.rs"]
mod approval_lease_target_kind;
mod approval_leases;
pub use approval_lease_target_kind::ApprovalLeaseTargetKind;
pub use approval_leases::{
    ActivateApprovalLeaseAckReply, ActivateApprovalLeaseAckRequest, ActivateApprovalLeaseReply,
    ActivateApprovalLeaseRequest, ApprovalLeaseDurationPreset, ApprovalLeaseEndedReason,
    ApprovalLeaseState, ApprovalLeaseTarget, ApprovalLeaseView, ClearApprovalLeaseReply,
    ClearApprovalLeaseRequest, ExpireApprovalLeaseReply, ExpireApprovalLeaseRequest,
    GrantApprovalLeaseReply, GrantApprovalLeaseRequest, ListApprovalLeasesReply,
    RevokeApprovalLeaseReply, RevokeApprovalLeaseRequest,
};
mod approval_offers;
mod approval_request_summary;
mod approval_request_views;
pub use approval_request_summary::{ApprovalSummaryEnding, ApprovalSummaryState, RequestSummary};
mod approval_values;
mod approval_wire_codec;
mod destination_admission;
mod destination_requests;
mod holder_requests;
mod offered_options;
mod older_mac_form;
mod parent_session_calls;
mod person_approval_replies;
mod question_fields;
mod tool_request_offer;

pub use answer_validation::{InvalidAnswer, check_answer};
pub use approval_answers::{
    Answer, ProviderAnswer, QuestionAnswer, QuestionAnswerValue, QuestionFieldAnswer,
    QuestionFieldAnswers,
};
pub use approval_digests::{
    ApprovalDigestError, InvalidApprovalDigest, RequestContentsDigest, canonical_json, sha256_url,
};
pub use approval_endings::{
    ApprovalDecision, CancelReason, DecidedBy, Delivery, Ending, HolderStopCause,
    InvalidApprovalEnding, ProviderStopCause, RequestState, SessionDecider, WaitingStatus,
};
pub use approval_holder_endings::{
    AcceptedApprovalDecision, DeliverEndingRequest, HolderEnding, PrivateEnding,
    ProviderCancellation,
};
pub use approval_offers::{
    ApprovalOffer, InvalidApprovalOffer, OfferView, ProviderHolder, QuestionOffer, Raise,
    RequestKind,
};
pub use approval_request_views::{
    DestinationEnding, EndingView, EndingViewWire, GiverDecision, ProviderEndingView,
    RequestStateView, RequestView, StandingEnding,
};
pub use approval_values::{
    APPROVAL_OFFER_MAX_BYTES, APPROVAL_WINDOW_HOURS, ApprovalOfferTooLarge, ApprovalWindow,
    CentralTime, DESCRIPTION_MAX_CHARACTERS, Description, InvalidApprovalOrdinal,
    InvalidApprovalText, InvalidApprovalWindow, InvalidQuestionNumber, LABEL_MAX_CHARACTERS, Label,
    MAX_OFFERED_OPTIONS, MAX_QUESTION_FIELDS, MAX_QUESTION_NUMBER_LENGTH,
    OLDER_MAC_DESCRIPTION_MAX_CHARACTERS, OLDER_MAC_LABEL_MAX_CHARACTERS,
    OLDER_MAC_MAX_FIELD_ORDINAL, OLDER_MAC_MAX_OFFERED_OPTIONS, OLDER_MAC_MAX_OPTION_ORDINAL,
    OLDER_MAC_MAX_QUESTION_FIELDS, OLDER_MAC_TITLE_MAX_CHARACTERS, OfferedOptionId,
    QUESTION_ANSWER_MAX_BYTES, QUESTION_OFFER_MAX_BYTES, QuestionAnswerTooLarge, QuestionFieldId,
    QuestionNumber, SUBJECT_MAX_CHARACTERS, Subject, TITLE_MAX_CHARACTERS, Title,
};
#[doc(hidden)]
pub use approval_wire_codec::decode_named_map;
pub use destination_admission::{AdmittedDestination, DestinationProjection};
pub use destination_requests::{
    DecideReply, DecideReplyWire, DecideRequest, PassOnReply, PassOnRequest,
    RetainedSessionDecision,
};
pub use holder_requests::{
    DeliverEndingReply, ErasedApprovalMarker, RaiseReceipt, RaiseReply, RegisterRunReply,
    RegisterRunRequest, RunRefusal, StopReceiptEnding, StopReply, StopRequest,
};
pub use offered_options::{
    OfferedOption, OfferedOptions, OptionEffect, OptionLifetime, RetainedOptionStorage,
    TransientOptionStorage,
};
pub use older_mac_form::{
    OLDER_MAC_NOTICE, OlderFormUnavailable, check_answer_for_older_mac, older_form,
};
pub use parent_session_calls::{
    ApprovalDestination, ApprovalNotice, ApprovalNoticeReply, ApprovalSessionCall,
    DecideApprovalAsSessionReply, DecideApprovalAsSessionRequest, ListApprovalsForSessionReply,
    ListApprovalsForSessionRequest, PassOnApprovalReply, PassOnApprovalRequest,
    ReadApprovalForSessionReply, ReadApprovalForSessionRequest,
};
pub use person_approval_replies::{
    ApprovalDecideReply, ApprovalInvalidReason, ApprovalListFilter, ApprovalListReply,
    ApprovalPageBudgetError, ApprovalReadReply,
};
pub use question_fields::{
    ChoiceOption, ChoiceOptions, InvalidChoiceRange, InvalidOfferedOptions, InvalidQuestionFields,
    MultiChoiceSelection, QuestionField, QuestionFields,
};
pub use tool_request_offer::{
    Attachment, AttachmentKind, Location, ProposedChange, ToolInput, ToolKind, ToolRequestOffer,
    ToolRequestOfferFields,
};
pub use workspace_ids::{ApprovalRequestId, CentralSessionId, RouterRunId};
