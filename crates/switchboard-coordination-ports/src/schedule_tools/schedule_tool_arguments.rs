#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The schedule tools' inputs as `/mcp/coordination` and `agent-collaboration schedule ...`
//! receive them: a v0 caller report beside each operation's own fields. A missing
//! `operationId` is minted by the application, once, before the write leaves the Router.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::{AutomationId, SessionId, SessionRef};
use workspace_model::PostText;
use workspace_model::automation_timing::TimingRule;
use workspace_model::s4b_schedule_wire::{
    OperationId, RunTimeoutSeconds, ScheduleCreatorView, ScheduleEnd, ScheduleLifecycleState,
    ScheduleOperation, SchedulePageLimit, ScheduleRunId, ScheduleRunStateKind, ThreadOwnership,
};

/// `schedule_create`: a schedule that prompts one session with an instruction at each
/// occurrence.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleCreateArguments {
    pub caller_session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<OperationId>,
    pub target: SessionRef,
    /// `ownThread` owns its thread alone, forever (disabling does not release it);
    /// `existingSession` sends to a session other schedules may also use.
    pub thread_ownership: ThreadOwnership,
    /// On the UTC 5-minute grid (300 seconds); off-grid is refused, never rounded.
    #[schemars(extend("x-gridSeconds" = 300))]
    pub timing: TimingRule,
    /// Required: `{"kind":"none"}` for a schedule that never ends, or the last mark it fires.
    pub ends_at: ScheduleEnd,
    pub instruction: PostText,
    /// 3600 when unstated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_timeout_seconds: Option<RunTimeoutSeconds>,
}

impl ScheduleCreateArguments {
    pub fn into_operation(self, mint: impl FnOnce() -> OperationId) -> ScheduleOperation {
        ScheduleOperation::Create {
            operation_id: self.operation_id.unwrap_or_else(mint),
            target: self.target,
            thread_ownership: self.thread_ownership,
            timing: self.timing,
            ends_at: self.ends_at,
            instruction: self.instruction,
            run_timeout_seconds: self.run_timeout_seconds.unwrap_or_default(),
        }
    }
}

/// `schedule_list`: one page of the schedules the caller may see.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleListArguments {
    pub caller_session_id: Option<SessionId>,
    #[serde(default)]
    pub state: Option<ScheduleLifecycleState>,
    #[serde(default)]
    pub target: Option<SessionRef>,
    #[serde(default)]
    pub creator: Option<ScheduleCreatorView>,
    #[serde(default)]
    pub limit: SchedulePageLimit,
    #[serde(default)]
    pub after_schedule_id: Option<AutomationId>,
}

impl ScheduleListArguments {
    #[must_use]
    pub fn into_operation(self) -> ScheduleOperation {
        ScheduleOperation::List {
            state: self.state,
            target: self.target,
            creator: self.creator,
            limit: self.limit,
            after_schedule_id: self.after_schedule_id,
        }
    }
}

/// `schedule_show`: one schedule.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleShowArguments {
    pub caller_session_id: Option<SessionId>,
    pub schedule_id: AutomationId,
}

impl ScheduleShowArguments {
    #[must_use]
    pub fn into_operation(self) -> ScheduleOperation {
        ScheduleOperation::Show {
            schedule_id: self.schedule_id,
        }
    }
}

/// `schedule_update_instruction`: later runs use the new text; recorded runs keep theirs.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleUpdateInstructionArguments {
    pub caller_session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<OperationId>,
    pub schedule_id: AutomationId,
    pub instruction: PostText,
}

impl ScheduleUpdateInstructionArguments {
    pub fn into_operation(self, mint: impl FnOnce() -> OperationId) -> ScheduleOperation {
        ScheduleOperation::UpdateInstruction {
            operation_id: self.operation_id.unwrap_or_else(mint),
            schedule_id: self.schedule_id,
            instruction: self.instruction,
        }
    }
}

/// `schedule_update_timeout`: how long later runs may take once their turn is accepted.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleUpdateTimeoutArguments {
    pub caller_session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<OperationId>,
    pub schedule_id: AutomationId,
    pub run_timeout_seconds: RunTimeoutSeconds,
}

impl ScheduleUpdateTimeoutArguments {
    pub fn into_operation(self, mint: impl FnOnce() -> OperationId) -> ScheduleOperation {
        ScheduleOperation::UpdateTimeout {
            operation_id: self.operation_id.unwrap_or_else(mint),
            schedule_id: self.schedule_id,
            run_timeout_seconds: self.run_timeout_seconds,
        }
    }
}

/// Which lifecycle change a `schedule_disable` or `schedule_enable` call makes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScheduleChange {
    /// Stops future firings; an own-thread schedule keeps its thread.
    Disable,
    Enable,
}

/// `schedule_disable` and `schedule_enable`: the creator, the target session or the owner
/// changes one schedule.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleChangeArguments {
    pub caller_session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<OperationId>,
    pub schedule_id: AutomationId,
}

impl ScheduleChangeArguments {
    pub fn into_operation(
        self,
        change: ScheduleChange,
        mint: impl FnOnce() -> OperationId,
    ) -> ScheduleOperation {
        let operation_id = self.operation_id.unwrap_or_else(mint);
        let schedule_id = self.schedule_id;
        match change {
            ScheduleChange::Disable => ScheduleOperation::Disable {
                operation_id,
                schedule_id,
            },
            ScheduleChange::Enable => ScheduleOperation::Enable {
                operation_id,
                schedule_id,
            },
        }
    }
}

/// `schedule_runs_list`: one page of the run log (U16), newest first.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleRunsListArguments {
    pub caller_session_id: Option<SessionId>,
    #[serde(default)]
    pub schedule_id: Option<AutomationId>,
    #[serde(default)]
    pub state: Option<ScheduleRunStateKind>,
    #[serde(default)]
    pub limit: SchedulePageLimit,
    #[serde(default)]
    pub after_run_id: Option<ScheduleRunId>,
}

impl ScheduleRunsListArguments {
    #[must_use]
    pub fn into_operation(self) -> ScheduleOperation {
        ScheduleOperation::RunsList {
            schedule_id: self.schedule_id,
            state: self.state,
            limit: self.limit,
            after_run_id: self.after_run_id,
        }
    }
}

/// `schedule_run_show`: one run.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleRunShowArguments {
    pub caller_session_id: Option<SessionId>,
    pub run_id: ScheduleRunId,
}

impl ScheduleRunShowArguments {
    #[must_use]
    pub fn into_operation(self) -> ScheduleOperation {
        ScheduleOperation::RunShow {
            run_id: self.run_id,
        }
    }
}
