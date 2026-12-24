//! ACP-side approval translation, inline hand-over point, and ended-event emission.

mod attachment;
mod handover;
mod translate_form;
mod translate_permission;
mod translate_question;
pub use translate_question::{
    QuestionReplyTable, translate_question_reply, translate_question_request,
};

pub use attachment::{AcpApprovalCustodyAttachment, ConnectionApprovalScope};
pub(crate) use attachment::{AdmitTranslatedAskError, AdmittedAskScope};
pub use handover::{AcpApprovalHarness, PendingAgentResponder, TurnWaitKey};
pub use translate_form::{FormReplyTable, encode_form_reply, translate_form_request};
pub use translate_permission::{
    PermissionReplyTable, encode_permission_reply, translate_permission_request,
};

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
#[path = "cancel_race_test.rs"]
mod cancel_race_tests;

#[cfg(test)]
#[path = "scope_fence_test.rs"]
mod scope_fence_tests;

#[cfg(test)]
#[path = "withdrawn_fence_test.rs"]
mod withdrawn_fence_tests;
