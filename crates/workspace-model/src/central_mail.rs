//! Central's typed mail and timer contract; delivery belongs to a later boundary.
use crate::{ChangeEvent, ChangePosition, ItemRef, PostText, RefusalReason, Timestamp};
use agent_automation::TimingRule;
use serde::{Deserialize, Serialize};
use workspace_ids::SessionRef;
use workspace_ids::{
    ActorIdentityId, AutomationId, ChangeId, MessageId, RequestId, ThreadId, WakeId, WorkspaceId,
};

/// A session's thread notices share one cadence across all workspaces.
#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema,
)]
pub enum NoticeCadence {
    #[default]
    #[serde(rename = "m10", alias = "m15")]
    M10,
    #[serde(rename = "m25")]
    M25,
    #[serde(rename = "m55")]
    M55,
}
impl NoticeCadence {
    #[must_use]
    pub const fn seconds(self) -> u32 {
        match self {
            Self::M10 => 600,
            Self::M25 => 1500,
            Self::M55 => 3300,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CentralMailRequest {
    pub request_id: RequestId,
    pub operation: CentralMailOperation,
}

/// The agent's send request. The Router stamps the wire operation from its outbox.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SendMessageRequest {
    pub to: SessionRef,
    pub body: PostText,
    pub delivery: MessageDelivery,
    #[serde(deserialize_with = "present_option")]
    #[schemars(required, schema_with = "Option::<MessageId>::json_schema")]
    pub reply_to: Option<MessageId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CentralMailOperation {
    SetNoticeCadence {
        cadence: NoticeCadence,
    },
    SendMessage {
        to: SessionRef,
        body: PostText,
        /// Required: a missing field is refused, never defaulted.
        delivery: MessageDelivery,
        /// The message this one answers, carried to the recipient as-is;
        /// required (null when it answers none).
        #[serde(deserialize_with = "present_option")]
        reply_to: Option<MessageId>,
        /// When the agent sent it, on the sender Mac's clock (the outbox row's
        /// creation stamp). Central counts the one seven-day delivery window
        /// and the 15-minute still-waiting notice from it, clamped to its own
        /// acceptance time.
        sent_at: Timestamp,
    },
    SetWake {
        target: SessionRef,
        /// Future UTC five-minute mark, with zero fractional seconds, within seven days.
        due_at: Timestamp,
        text: PostText,
    },
    CancelWake {
        wake_id: WakeId,
    },
    SetAutomation {
        target: SessionRef,
        /// At uses UTC five-minute marks; durations are positive multiples of 300
        /// seconds; cron selects only five-minute values and UTC-aligned occurrences.
        timing: TimingRule,
        text: PostText,
    },
    DisableAutomation {
        automation_id: AutomationId,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CentralMailAnswer {
    NoticeCadenceSet {
        cadence: NoticeCadence,
    },
    Queued {
        message_id: MessageId,
    },
    WakeSet {
        wake_id: WakeId,
        due_at: Timestamp,
    },
    WakeCancelled {
        wake_id: WakeId,
    },
    AutomationSet {
        automation_id: AutomationId,
        next_due_at: Option<Timestamp>,
        state: AutomationState,
    },
    AutomationDisabled {
        automation_id: AutomationId,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CentralMailResult {
    Done(CentralMailAnswer),
    Refused(CentralMailRefusal),
    Conflict,
    OutcomeUnknown,
    CentralUnavailable,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CentralMailRefusal {
    NotSession,
    TimeOutOfRange {
        field: String,
    },
    TimingViolation {
        field: String,
        requirement: TimingRequirement,
    },
    Workspace(RefusalReason),
    UnknownSession {
        target: SessionRef,
    },
    RecipientSessionClosed {
        target: SessionRef,
    },
    RecipientSessionEnded {
        target: SessionRef,
    },
    NoOccurrence,
    InvalidInput {
        field: String,
    },
    WakeNotFound {
        wake_id: WakeId,
    },
    WakeAlreadyFired {
        wake_id: WakeId,
    },
    AutomationNotFound {
        automation_id: AutomationId,
    },
    AutomationAlreadyDone {
        automation_id: AutomationId,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TimingRequirement {
    FiveMinuteGrid,
    WithinSevenDays,
    FutureTime,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MessageBody {
    Direct {
        body: PostText,
        /// Stored inside the message body JSON; required on decode.
        delivery: MessageDelivery,
        /// The message this one answers; required on decode (null for none).
        #[serde(deserialize_with = "present_option")]
        reply_to: Option<MessageId>,
    },
    Notice {
        items: Vec<NoticeItem>,
    },
    Wake {
        wake_id: WakeId,
        text: PostText,
        /// How an S4a wake's message enters its session; a timer wake names none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delivery: Option<MessageDelivery>,
        /// The session incarnation an S4a wake was made for; a timer wake names none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation_guard: Option<workspace_ids::CentralSessionId>,
    },
    Automation {
        automation_id: AutomationId,
        text: PostText,
    },
    /// The sender's first outcome, offered for 24 hours.
    DeliveryOutcome {
        message_id: MessageId,
        /// The sender Router's outbox request that created the message.
        request_id: RequestId,
        outcome: MessageOutcome,
    },
}

/// What the sender is told about a direct message: once that it still waits, and
/// how it ended. A normal delivery sends nothing: the sender's receipt already
/// covers it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum MessageOutcome {
    Refused {
        reason: MessageRefusal,
    },
    DeliveryNotConfirmed,
    DeliveredSeenNotConfirmed {
        arrived_at: Timestamp,
    },
    /// Not an ending: Central keeps offering the message until `cutoff`.
    /// `arrived_at` is null while the recipient's Mac has not taken it.
    StillWaiting {
        #[serde(deserialize_with = "present_option")]
        #[cfg_attr(
            all(feature = "wire-export", not(target_arch = "wasm32")),
            specta(type = Option<Timestamp>)
        )]
        #[schemars(required, schema_with = "Option::<Timestamp>::json_schema")]
        arrived_at: Option<Timestamp>,
        cutoff: Timestamp,
    },
}

/// Why the recipient refused a message.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum MessageRefusal {
    SessionClosed,
    /// The receiving Router has no harness that owns this session.
    UnknownSession,
    /// More than one local harness claims the same provider session id.
    AmbiguousSession,
    /// The recipient session was in a turn and its harness cannot take a
    /// notice into a running turn. The Mac holds nothing for later.
    CannotSteer,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum ReceiptKind {
    Delivered { arrived_at: Timestamp },
    Seen { completed_at: Timestamp },
    Refused { reason: MessageRefusal },
    NotKnown {},
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum ReceiptResult {
    Recorded,
    AlreadySettled,
    NotApplicable,
    NoSuchMessage,
}

/// The sender's view of a direct message's delivery.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum MessageStatus {
    Sent {
        deadline_passed: bool,
    },
    Delivered {
        arrived_at: Timestamp,
        deadline_passed: bool,
    },
    Seen {
        completed_at: Timestamp,
    },
    Refused {
        reason: MessageRefusal,
    },
    NotFound {},
}

/// How the recipient Router hands a direct message to its session.
#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum MessageDelivery {
    #[default]
    Auto,
    Queue,
    Steer,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NoticeItem {
    pub workspace_id: WorkspaceId,
    pub thread_id: Option<ThreadId>,
    pub change_id: ChangeId,
    pub position: ChangePosition,
    pub item: ItemRef,
    pub actor: ActorIdentityId,
    pub event: ChangeEvent,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum MessageState {
    Queued,
    Delivered,
    Cancelled,
    Failed { reason: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum MessageSender {
    Actor(ActorIdentityId),
    Central,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageRecord {
    pub message_id: MessageId,
    pub sender: MessageSender,
    pub target: SessionRef,
    pub body: MessageBody,
    pub state: MessageState,
    pub source: Option<NoticeSource>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl MessageRecord {
    /// Builds a queued message from central using its already validated id.
    pub fn queued_central(
        message_id: MessageId,
        target: SessionRef,
        body: MessageBody,
        now: Timestamp,
    ) -> Self {
        Self {
            message_id,
            sender: MessageSender::Central,
            target,
            body,
            state: MessageState::Queued,
            source: None,
            created_at: now,
            updated_at: now,
        }
    }
}

/// Non-destructive view of one session's queued messages in stable UUIDv7 order.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionQueue {
    pub session: SessionRef,
    pub messages: Vec<MessageRecord>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NoticeSource {
    pub change_id: ChangeId,
    pub recipient_actor: ActorIdentityId,
    pub workspace_id: WorkspaceId,
    pub thread_id: Option<ThreadId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WakeState {
    Active,
    Done,
    Disabled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AutomationState {
    Active,
    Done,
    Disabled,
}

#[cfg(test)]
#[path = "central_mail_test.rs"]
mod tests;

/// An Option field that must be present (null allowed). Serde's derive would
/// otherwise decode a missing Option as None; a `deserialize_with` field is
/// required, so a missing `replyTo` is refused, never coerced (AGENTS.md).
fn present_option<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}
