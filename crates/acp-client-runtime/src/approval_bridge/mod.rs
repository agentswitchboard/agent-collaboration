//! ACP-side approval translation, inline hand-over point, and ended-event emission.

mod attachment;
mod form_decimal;
mod form_reply_encode;
mod form_rules;
mod handover;
mod incoming_permission;
mod translate_form;
mod translate_permission;
mod translate_question;
mod unanswered_ask;
mod unanswered_ask_reason;
mod unanswered_ask_words;

pub use attachment::{AcpApprovalCustodyAttachment, ConnectionApprovalScope};
pub(crate) use attachment::{AdmitTranslatedAskError, AdmittedAskScope};
pub use form_reply_encode::{FormReplyOutcome, encode_form_reply};
pub(crate) use form_rules::diagnose_unreadable_form;
pub use handover::{AcpApprovalHarness, PendingAgentResponder, TurnWaitKey};
pub use incoming_permission::IncomingPermissionRequest;
pub use translate_form::{FormReplyTable, translate_form_request};
pub use translate_permission::{
    PermissionReplyTable, encode_permission_reply, translate_incoming_permission_request,
    translate_permission_request,
};
pub use translate_question::{
    CursorAskQuestionWire, CursorQuestionReplyTable, encode_cursor_question_reply,
    translate_cursor_question_request,
};
pub(crate) use unanswered_ask::OpenAsk;
pub(crate) use unanswered_ask_reason::on_unshowable_ask;
pub use unanswered_ask_reason::{
    AskingRun, NoAnswerCarriers, NoAnswerReason, OpenAskCount, UnansweredAsk, UnansweredAskSink,
    no_answer_reason,
};
pub use unanswered_ask_words::correction_message;

/// Hard translation fault when an incoming reply cannot be mapped losslessly back to ACP.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ReplyTranslationFault {
    #[error("ending kind does not match the waiting request kind")]
    WrongEndingKind,
    #[error("selected option ordinal does not exist in the offered option table")]
    UnknownOptionOrdinal,
    #[error("answer references a field ordinal not present in the offered question")]
    UnknownFieldOrdinal,
    #[error("answer contains duplicate entries for the same field ordinal")]
    DuplicateFieldOrdinal,
    #[error("required question field answer is missing")]
    MissingRequiredField,
    #[error("field answer value kind or cardinality does not match the offered field")]
    InvalidFieldValue,
}

#[cfg(test)]
#[path = "translate_test.rs"]
mod translate_tests;

#[cfg(test)]
#[path = "form_rules_hegel_test.rs"]
mod form_rules_hegel_tests;

#[cfg(test)]
#[path = "form_borders_test.rs"]
mod form_borders_tests;

#[cfg(test)]
#[path = "unanswered_ask_test.rs"]
mod unanswered_ask_tests;

#[cfg(test)]
#[path = "cancel_race_test.rs"]
mod cancel_race_tests;

#[cfg(test)]
#[path = "scope_fence_test.rs"]
mod scope_fence_tests;

#[cfg(test)]
#[path = "withdrawn_fence_test.rs"]
mod withdrawn_fence_tests;
