//! Inputs, durable operation state, and settlements for provider conversations.
use super::{
    AppliedProviderSetting, CodexGeneration, ConversationBindingIdentity, Deserialize,
    EffectiveProviderSettings, EndpointRef, FailedProviderSetting, InvalidProviderSetting,
    JsonSchema, MessageContent, MessageText, NonEmptyText, NotAppliedProviderSetting,
    ObservationTimestamp, OperationId, PositiveSeconds, ProviderIdentity, ProviderRequestedPolicy,
    ProviderRequestedSettings, ProviderWorkingDirectory, Serialize, SessionRef,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestedSessionKind {
    #[default]
    Delegate,
    Ordinary,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderOperationKind {
    ConversationCreate,
    ConversationLoad,
    ConversationResume,
    ConversationClose,
    ConversationReopen,
    ConversationPrompt,
    ConversationCancel,
}

impl ProviderOperationKind {
    #[must_use]
    pub const fn is_session_control(self) -> bool {
        matches!(self, Self::ConversationClose | Self::ConversationReopen)
    }

    /// Whether an unknown outcome can hold other work back. A create's never does: a second
    /// start cannot repeat the first, and nobody knows a session of it.
    #[must_use]
    pub const fn unknown_outcome_blocks(self) -> bool {
        !matches!(self, Self::ConversationCreate)
    }

    /// A completed load or resume no longer owns local session admission.
    #[must_use]
    pub const fn is_restore(self) -> bool {
        matches!(self, Self::ConversationLoad | Self::ConversationResume)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderOperationStage {
    Admitted,
    MayHaveDispatched,
    Terminal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConversationOperationFailureStage {
    Discovery,
    Validation,
    Binding,
    Admission,
    Dispatch,
    Settlement,
    Reconciliation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderOperationEffect {
    None,
    Applied,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderReconciliationState {
    Unresolved,
    Confirmed,
    NotReconcilable,
}

#[derive(Clone, Debug, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ConversationOperationQueueState {
    RouterQueued {
        /// What it waits for beside the running turn. A program that does not know this field
        /// passes over it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        waiting: Option<QueueWait>,
    },
    NotSubmitted {
        reason: String,
    },
}

impl ConversationOperationQueueState {
    /// Queued, with nothing to say but that.
    pub const QUEUED: Self = Self::RouterQueued { waiting: None };
}

#[derive(Clone, Debug, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueWait {
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<ObservationTimestamp>,
}

#[derive(Clone, Debug, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationOperationSnapshot {
    pub operation_id: OperationId,
    pub operation: ProviderOperationKind,
    pub binding: ConversationBindingIdentity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<SessionRef>,
    pub stage: ProviderOperationStage,
    pub effect: ProviderOperationEffect,
    pub reconciliation: ProviderReconciliationState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_stop_reason: Option<ProviderPromptStopReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue_state: Option<ConversationOperationQueueState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_id: Option<session_event_model::InputId>,
    pub admitted_at: ObservationTimestamp,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_at: Option<ObservationTimestamp>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConversationAdmissionState {
    Admitted,
    Existing,
}

#[derive(Clone, Debug, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationOperationSubmission {
    pub admission: ConversationAdmissionState,
    pub operation: ConversationOperationSnapshot,
}

#[derive(Clone, Debug, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationCreateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_kind: Option<RequestedSessionKind>,
    pub operation_id: OperationId,
    pub endpoint: EndpointRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<CodexGeneration>,
    pub working_directory: ProviderWorkingDirectory,
    pub created_by: ProviderIdentity,
    pub approver: ProviderIdentity,
    pub requested_policy: ProviderRequestedPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<ProviderRequestedSettings>,
    /// Folders the creator names as work roots for a session started in auto,
    /// on top of the Router's list (D1 R18). Absolute paths.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub work_roots: Vec<ProviderWorkingDirectory>,
    /// Explicit Central enrolled `MachineId` when targeting a remote Mac for
    /// cross-Mac session creation (kept distinct from Host `endpoint.service_id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_machine_id: Option<String>,
    /// The Mac owner's approved `session_full_access` for this exact create
    /// (D119, P1). A full-access mode without one is refused; with one, the
    /// Host uses it once at Central before anything launches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_access_approval_id: Option<workspace_ids::SessionApprovalId>,
}

#[derive(Clone, Debug, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationLoadRequest {
    pub operation_id: OperationId,
    pub target: SessionRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<CodexGeneration>,
    pub working_directory: ProviderWorkingDirectory,
    pub requested_by: ProviderIdentity,
    pub approver: ProviderIdentity,
    pub requested_policy: ProviderRequestedPolicy,
}

#[derive(Clone, Debug, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationResumeRequest {
    pub operation_id: OperationId,
    pub target: SessionRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<CodexGeneration>,
    pub working_directory: ProviderWorkingDirectory,
    pub requested_by: ProviderIdentity,
    pub approver: ProviderIdentity,
    pub requested_policy: ProviderRequestedPolicy,
}

#[derive(Clone, Debug, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationCloseRequest {
    pub operation_id: OperationId,
    pub target: SessionRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<CodexGeneration>,
    pub requested_by: ProviderIdentity,
    pub approver: ProviderIdentity,
}

#[derive(Clone, Debug, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationReopenRequest {
    pub operation_id: OperationId,
    pub target: SessionRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<CodexGeneration>,
    pub requested_by: ProviderIdentity,
    pub approver: ProviderIdentity,
}

#[derive(Clone, Debug, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationPromptRequest {
    pub operation_id: OperationId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_id: Option<session_event_model::InputId>,
    pub target: SessionRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<CodexGeneration>,
    pub requested_by: ProviderIdentity,
    pub approver: ProviderIdentity,
    pub prompt: MessageContent,
    /// What a busy session does with the prompt (D1 R12): auto steers if the
    /// agent can and otherwise refuses with CannotSteer; queue waits in the
    /// session's line; steer steers or is refused.
    #[serde(default, skip_serializing_if = "crate::MessageDelivery::is_auto")]
    pub delivery: crate::MessageDelivery,
}

#[derive(Clone, Debug, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationCancelRequest {
    pub operation_id: OperationId,
    pub target_operation_id: OperationId,
    pub target: SessionRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<CodexGeneration>,
    pub requested_by: ProviderIdentity,
    pub approver: ProviderIdentity,
}

#[derive(Clone, Debug, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationOperationShowRequest {
    pub operation_id: OperationId,
}

#[derive(Clone, Debug, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationOperationWaitRequest {
    pub operation_id: OperationId,
    pub timeout_seconds: PositiveSeconds,
}

#[derive(Clone, Debug, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationOperationReconcileRequest {
    pub operation_id: OperationId,
}

#[derive(Clone, Debug, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderPromptStopReason {
    EndTurn,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
    Cancelled,
    Unknown(String),
}

#[derive(Clone, Debug, JsonSchema, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ConversationOperationSettlement {
    Created {
        target: SessionRef,
        effective_settings: EffectiveProviderSettings,
    },
    CreatedWithoutSettings {
        target: SessionRef,
        applied: Vec<AppliedProviderSetting>,
        failed: Vec<FailedProviderSetting>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        not_applied: Vec<NotAppliedProviderSetting>,
    },
    Loaded {
        target: SessionRef,
        effective_settings: EffectiveProviderSettings,
    },
    Resumed {
        target: SessionRef,
        effective_settings: EffectiveProviderSettings,
        history: crate::ProviderHistoryAvailability,
    },
    Closed {
        target: SessionRef,
        /// The agent offers no session/close, so the Router closed the
        /// session itself: it interrupted the turn and released the session,
        /// and the agent kept no close of its own (D1 R14).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        router_closed: bool,
    },
    Reopened {
        target: SessionRef,
    },
    PromptCompleted {
        target: SessionRef,
        stop_reason: ProviderPromptStopReason,
        #[serde(skip_serializing_if = "Option::is_none")]
        response: Option<MessageText>,
    },
    CancelRequested {
        target: SessionRef,
        target_operation_id: OperationId,
    },
    /// Accepted into the running turn (D1 R12). It doesn't claim the turn
    /// finished and carries no reply of its own; the reply belongs to that turn.
    Steered {
        target: SessionRef,
        /// The running turn's approver, when it differs from the one this
        /// request named: a steered message's work is approved by the turn's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_approver: Option<crate::ProviderIdentity>,
    },
    /// The agent answered a steer by starting a turn of its own (D1 R10). The turn is still
    /// running: this says which one, and neither that it finished nor what it replied.
    SteerStartedTurn {
        target: SessionRef,
        turn_id: NonEmptyText,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConversationOutputUnavailableReason {
    HostRestarted,
    NotRetained,
    OutputLimitExceeded,
    OutputInvalid,
}

#[derive(Clone, Debug, JsonSchema, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
// The variant size gap clears the lint threshold only on 64-bit targets.
#[cfg_attr(
    not(target_arch = "wasm32"),
    expect(
        clippy::large_enum_variant,
        reason = "a settled output is the common wait result; the other variants are small markers of this wire shape"
    )
)]
pub enum ConversationOperationWaitOutput {
    Pending,
    Available {
        settlement: ConversationOperationSettlement,
    },
    OutputUnavailable {
        reason: ConversationOutputUnavailableReason,
    },
}

#[derive(Clone, Debug, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationOperationWaitResult {
    pub operation: ConversationOperationSnapshot,
    pub output: ConversationOperationWaitOutput,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConversationOperationFailureKind {
    CrossWorkspaceDelegateDenied,
    MachineOwnerNotMember,
    CreatorNotAllowed,
    Ambiguous,
    DefaultNotAllowed,
    NoAllowedWorkspace,
    LegacySettingsSection,
    Overloaded,
    InvalidRequest,
    InvalidSetting,
    SettingsUnresolved,
    UnsupportedCapability,
    AuthenticationRequired,
    PermissionRejected,
    Busy,
    NotFound,
    ProviderSessionNotFound,
    SessionClosed,
    SessionArchived,
    NotAuthorized,
    StaleGeneration,
    Unavailable,
    ProviderRejected,
    ProtocolViolation,
    OutcomeUnknown,
    /// The session is in a turn and its agent can't take input mid-turn: the
    /// prompt was not sent, and the caller chooses to queue it or interrupt
    /// the turn (D1 R12).
    CannotSteer,
    /// No turn is running. Send a prompt or use auto to start a turn.
    NoActiveTurn,
}

#[derive(Clone, Debug, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationOperationFailure {
    pub kind: ConversationOperationFailureKind,
    pub stage: ConversationOperationFailureStage,
    pub effect: ProviderOperationEffect,
    pub message: NonEmptyText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<OperationId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invalid_setting: Option<InvalidProviderSetting>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_code: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<SessionRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<EndpointRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub availability: Option<crate::EndpointAvailability>,
}

#[cfg(test)]
#[path = "provider_operation_contract_test.rs"]
mod tests;
