#![deny(clippy::wildcard_enum_match_arm)]
//! What a wake delivery hands to message delivery, and every outcome it can come back with.
use central_engine_model::EngineTime;
use serde::{Deserialize, Serialize};
use workspace_ids::{CentralSessionId, MessageId, SessionRef, WakeId};
use workspace_model::PostText;
use workspace_model::automation_timing::OccurrenceId;
use workspace_model::central_mail::MessageDelivery;

/// Which wake occurrence a delivery stands for.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeOrigin {
    pub wake_id: WakeId,
    pub occurrence_id: OccurrenceId,
}

/// The whole payload of one wake message, kept on the delivery so a restart can send it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HandoffRequest {
    pub message_id: MessageId,
    pub target: SessionRef,
    pub text: PostText,
    pub delivery: MessageDelivery,
    pub generation_guard: Option<CentralSessionId>,
    pub origin: WakeOrigin,
}

/// The session's acceptance of a message.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HandoffReceipt {
    pub message_id: MessageId,
    pub accepted_at: EngineTime,
}

/// A known non-submission that may succeed later.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TemporaryFailure {
    /// The target's Router was not connected to Central.
    MachineNotConnected,
    /// The target's Router refused this time and said a later try may work.
    RetryableRefusal,
}

/// A refusal no retry can change.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermanentFailure {
    SessionGone,
    SessionClosed,
    MachineRevoked,
    /// The session's guard named another incarnation than the one at the address.
    GenerationMismatch,
}

/// What one hand-off attempt, or a later reconciliation, found.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum HandoffOutcome {
    Accepted {
        receipt: HandoffReceipt,
    },
    /// Known not submitted, for a reason that may pass.
    KnownNotSubmitted {
        reason: TemporaryFailure,
    },
    PermanentFailure {
        reason: PermanentFailure,
    },
    /// The result was lost: the message may or may not have reached the session.
    Uncertain,
}
