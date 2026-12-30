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
use workspace_model::s4b_schedule_wire::{FreshSessionLaunchConfig, InstructionId, RunSessionMode};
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub catch_up_on_reconnect: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_session_mode: Option<RunSessionMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh_launch: Option<FreshSessionLaunchConfig>,
    /// On the UTC 5-minute grid (300 seconds); off-grid is refused, never rounded.
    #[schemars(extend("x-gridSeconds" = 300))]
    pub timing: TimingRule,
    /// Required: `{"kind":"none"}` for a schedule that never ends, or the last mark it fires.
    pub ends_at: ScheduleEnd,
    pub instruction: PostText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction_template_id: Option<InstructionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction_revision: Option<u32>,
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
            catch_up_on_reconnect: self.catch_up_on_reconnect,
            run_session_mode: self.run_session_mode,
            fresh_launch: self.fresh_launch.map(Box::new),
            timing: self.timing,
            ends_at: self.ends_at,
            instruction: self.instruction,
            instruction_template_id: self.instruction_template_id,
            instruction_revision: self.instruction_revision,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction_template_id: Option<InstructionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction_revision: Option<u32>,
}

impl ScheduleUpdateInstructionArguments {
    pub fn into_operation(self, mint: impl FnOnce() -> OperationId) -> ScheduleOperation {
        ScheduleOperation::UpdateInstruction {
            operation_id: self.operation_id.unwrap_or_else(mint),
            schedule_id: self.schedule_id,
            instruction: self.instruction,
            instruction_template_id: self.instruction_template_id,
            instruction_revision: self.instruction_revision,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleUpdateTimingArguments {
    pub caller_session_id: Option<SessionId>,
    pub operation_id: Option<OperationId>,
    pub schedule_id: AutomationId,
    pub timing: TimingRule,
    pub ends_at: ScheduleEnd,
}
impl ScheduleUpdateTimingArguments {
    pub fn into_operation(self, mint: impl FnOnce() -> OperationId) -> ScheduleOperation {
        ScheduleOperation::UpdateTiming {
            operation_id: self.operation_id.unwrap_or_else(mint),
            schedule_id: self.schedule_id,
            timing: self.timing,
            ends_at: self.ends_at,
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

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleCreateInstructionArguments {
    pub caller_session_id: Option<SessionId>,
    pub operation_id: Option<OperationId>,
    pub name: PostText,
    pub body: PostText,
}
impl ScheduleCreateInstructionArguments {
    pub fn into_operation(self, operation_id: OperationId) -> ScheduleOperation {
        ScheduleOperation::CreateInstruction {
            operation_id,
            name: self.name,
            body: self.body,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleUpdateInstructionTemplateArguments {
    pub caller_session_id: Option<SessionId>,
    pub operation_id: Option<OperationId>,
    pub instruction_id: InstructionId,
    pub body: PostText,
}
impl ScheduleUpdateInstructionTemplateArguments {
    pub fn into_operation(self, operation_id: OperationId) -> ScheduleOperation {
        ScheduleOperation::UpdateInstructionTemplate {
            operation_id,
            instruction_id: self.instruction_id,
            body: self.body,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleShowInstructionArguments {
    pub caller_session_id: Option<SessionId>,
    pub instruction_id: InstructionId,
    pub revision: Option<u32>,
}
impl ScheduleShowInstructionArguments {
    pub fn into_operation(self) -> ScheduleOperation {
        ScheduleOperation::ShowInstruction {
            instruction_id: self.instruction_id,
            revision: self.revision,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleListInstructionsArguments {
    pub caller_session_id: Option<SessionId>,
    pub after_instruction_id: Option<InstructionId>,
    #[serde(default)]
    pub limit: SchedulePageLimit,
}
impl ScheduleListInstructionsArguments {
    pub fn into_operation(self) -> ScheduleOperation {
        ScheduleOperation::ListInstructions {
            after_instruction_id: self.after_instruction_id,
            limit: self.limit,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleListInstructionRevisionsArguments {
    pub caller_session_id: Option<SessionId>,
    pub instruction_id: InstructionId,
    pub after_revision: Option<u32>,
    #[serde(default)]
    pub limit: SchedulePageLimit,
}
impl ScheduleListInstructionRevisionsArguments {
    pub fn into_operation(self) -> ScheduleOperation {
        ScheduleOperation::ListInstructionRevisions {
            instruction_id: self.instruction_id,
            after_revision: self.after_revision,
            limit: self.limit,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleExportArguments {
    pub caller_session_id: Option<SessionId>,
    pub schedule_id: AutomationId,
}
impl ScheduleExportArguments {
    pub fn into_operation(self) -> ScheduleOperation {
        ScheduleOperation::Export {
            schedule_id: self.schedule_id,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleImportArguments {
    pub caller_session_id: Option<SessionId>,
    pub operation_id: Option<OperationId>,
    pub target: SessionRef,
    pub jsonl: String,
}
impl ScheduleImportArguments {
    pub fn into_operation(self, operation_id: OperationId) -> ScheduleOperation {
        ScheduleOperation::Import {
            operation_id,
            target: self.target,
            jsonl: self.jsonl,
        }
    }
}
