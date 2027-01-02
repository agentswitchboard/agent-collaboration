#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The wake tools' inputs as `/mcp/coordination` and `agent-collaboration wake ...` receive
//! them: a v0 caller report beside each operation's own fields. A missing `operationId` is
//! minted by the application, once, before the write leaves the Router.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::{CentralSessionId, ChangeId, SessionId, SessionRef, WakeId};
use workspace_model::PostText;
use workspace_model::automation_timing::{DeliveryId, ExpiryRule, TimingRule};
use workspace_model::central_mail::MessageDelivery;
use workspace_model::s4a_wake_wire::{
    ExpiryRuleSchema, FirstFireCursor, FirstFireWaitSeconds, OnExistingWake, OperationId,
    WakeOperation, WakePageLimit, WakeStateFilter,
};

/// `wake_send`: arrange one wake for an exact session.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeSendArguments {
    pub caller_session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<OperationId>,
    pub target: SessionRef,
    /// On the UTC 5-minute grid (300 seconds); off-grid is refused, never rounded.
    #[schemars(extend("x-gridSeconds" = 300, "x-maxDueHorizonSeconds" = 604_800))]
    pub timing: TimingRule,
    /// Required. A repeating wake ends at most 7 days after creation; use schedules for longer.
    #[schemars(with = "ExpiryRuleSchema")]
    pub expiry: ExpiryRule,
    pub text: PostText,
    pub delivery_mode: MessageDelivery,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_guard: Option<CentralSessionId>,
    pub on_existing: OnExistingWake,
}

impl WakeSendArguments {
    pub fn into_operation(self, mint: impl FnOnce() -> OperationId) -> WakeOperation {
        WakeOperation::Send {
            operation_id: self.operation_id.unwrap_or_else(mint),
            target: self.target,
            timing: self.timing,
            expiry: self.expiry,
            text: self.text,
            delivery_mode: self.delivery_mode,
            generation_guard: self.generation_guard,
            on_existing: self.on_existing,
        }
    }
}

/// `wake_list`: one page of the wakes the caller may see.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeListArguments {
    pub caller_session_id: Option<SessionId>,
    #[serde(default)]
    pub state: Option<WakeStateFilter>,
    #[serde(default)]
    pub target: Option<SessionRef>,
    #[serde(default)]
    pub limit: WakePageLimit,
    #[serde(default)]
    pub after_wake_id: Option<WakeId>,
}

impl WakeListArguments {
    #[must_use]
    pub fn into_operation(self) -> WakeOperation {
        WakeOperation::List {
            state: self.state,
            target: self.target,
            limit: self.limit,
            after_wake_id: self.after_wake_id,
        }
    }
}

/// `wake_show`: one wake.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeShowArguments {
    pub caller_session_id: Option<SessionId>,
    pub wake_id: WakeId,
}

impl WakeShowArguments {
    #[must_use]
    pub fn into_operation(self) -> WakeOperation {
        WakeOperation::Show {
            wake_id: self.wake_id,
        }
    }
}

/// Which lifecycle change a `wake_cancel`, `wake_pause` or `wake_resume` call makes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeLifecycleChange {
    Cancel,
    Pause,
    Resume,
}

/// `wake_cancel`, `wake_pause` and `wake_resume`: the creator, the target session or the
/// owner changes one wake.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeLifecycleArguments {
    pub caller_session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<OperationId>,
    pub wake_id: WakeId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_change_id: Option<ChangeId>,
}

impl WakeLifecycleArguments {
    pub fn into_operation(
        self,
        change: WakeLifecycleChange,
        mint: impl FnOnce() -> OperationId,
    ) -> WakeOperation {
        let operation_id = self.operation_id.unwrap_or_else(mint);
        let (wake_id, expected_change_id) = (self.wake_id, self.expected_change_id);
        match change {
            WakeLifecycleChange::Cancel => WakeOperation::Cancel {
                operation_id,
                wake_id,
                expected_change_id,
            },
            WakeLifecycleChange::Pause => WakeOperation::Pause {
                operation_id,
                wake_id,
                expected_change_id,
            },
            WakeLifecycleChange::Resume => WakeOperation::Resume {
                operation_id,
                wake_id,
                expected_change_id,
            },
        }
    }
}

/// `wake_delivery_list`: one page of a wake's deliveries.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeDeliveryListArguments {
    pub caller_session_id: Option<SessionId>,
    pub wake_id: WakeId,
    #[serde(default)]
    pub limit: WakePageLimit,
    #[serde(default)]
    pub after_delivery_id: Option<DeliveryId>,
}

impl WakeDeliveryListArguments {
    #[must_use]
    pub fn into_operation(self) -> WakeOperation {
        WakeOperation::DeliveryList {
            wake_id: self.wake_id,
            limit: self.limit,
            after_delivery_id: self.after_delivery_id,
        }
    }
}

/// `wake_delivery_show`: one delivery.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeDeliveryShowArguments {
    pub caller_session_id: Option<SessionId>,
    pub delivery_id: DeliveryId,
}

impl WakeDeliveryShowArguments {
    #[must_use]
    pub fn into_operation(self) -> WakeOperation {
        WakeOperation::DeliveryShow {
            delivery_id: self.delivery_id,
        }
    }
}

/// Delivery writes keep the older discard of uncertain deliveries distinct.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeDeliveryChange {
    /// Settle from evidence Central reads; never a manual mark of delivery.
    Reconcile,
    Discard,
    RetryDelivery,
    DiscardDelivery,
}

/// One write on one delivery.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeDeliveryWriteArguments {
    pub caller_session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<OperationId>,
    pub delivery_id: DeliveryId,
}

impl WakeDeliveryWriteArguments {
    pub fn into_operation(
        self,
        change: WakeDeliveryChange,
        mint: impl FnOnce() -> OperationId,
    ) -> WakeOperation {
        let operation_id = self.operation_id.unwrap_or_else(mint);
        let delivery_id = self.delivery_id;
        match change {
            WakeDeliveryChange::Reconcile => WakeOperation::DeliveryReconcile {
                operation_id,
                delivery_id,
            },
            WakeDeliveryChange::Discard => WakeOperation::DeliveryDiscard {
                operation_id,
                delivery_id,
            },
            WakeDeliveryChange::RetryDelivery => WakeOperation::RetryDelivery {
                operation_id,
                delivery_id,
            },
            WakeDeliveryChange::DiscardDelivery => WakeOperation::DiscardDelivery {
                operation_id,
                delivery_id,
            },
        }
    }
}

/// `wake_operation_show`: what Central recorded for one operation id.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeOperationShowArguments {
    pub caller_session_id: Option<SessionId>,
    pub operation_id: OperationId,
}

impl WakeOperationShowArguments {
    #[must_use]
    pub fn into_operation(self) -> WakeOperation {
        WakeOperation::OperationShow {
            operation_id: self.operation_id,
        }
    }
}

/// `wake_wait_first_fire`: hold until a wake first fires, up to 1500 seconds.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeWaitFirstFireArguments {
    pub caller_session_id: Option<SessionId>,
    pub wake_id: WakeId,
    #[serde(default)]
    pub timeout_seconds: FirstFireWaitSeconds,
    #[serde(default)]
    pub cursor: Option<FirstFireCursor>,
}

impl WakeWaitFirstFireArguments {
    /// The wait for the port, under a wait id the application mints once for it.
    pub fn into_wait(self, mint: impl FnOnce() -> OperationId) -> super::FirstFireWait {
        super::FirstFireWait {
            wait_id: mint(),
            wake_id: self.wake_id,
            timeout: self.timeout_seconds,
            after_cursor: self.cursor,
        }
    }
}
