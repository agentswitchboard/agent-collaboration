#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Typed calls to coordination's schedule tools.

use collaboration_protocol::McpEndpoint;
use serde::{Deserialize, Serialize};
use switchboard_coordination_ports::schedule_tools::{
    ScheduleAnswer, ScheduleChangeArguments, ScheduleCreateArguments,
    ScheduleCreateInstructionArguments, ScheduleExportArguments, ScheduleImportArguments,
    ScheduleListArguments, ScheduleListInstructionRevisionsArguments,
    ScheduleListInstructionsArguments, ScheduleRunShowArguments, ScheduleRunsListArguments,
    ScheduleShowArguments, ScheduleShowInstructionArguments, ScheduleToolResult,
    ScheduleUpdateInstructionArguments, ScheduleUpdateInstructionTemplateArguments,
    ScheduleUpdateTimeoutArguments, ScheduleUpdateTimingArguments,
};

use super::{ClientError, CollaborationClient};
use crate::api_connection::{DEFAULT_CALL_TIMEOUT, ToolAnswer, rejection_from_tool_failure};

impl CollaborationClient {
    pub async fn schedule_create_instruction(
        &self,
        arguments: ScheduleCreateInstructionArguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        self.schedule_call("schedule_create_instruction", &arguments)
            .await
    }
    pub async fn schedule_update_instruction_template(
        &self,
        arguments: ScheduleUpdateInstructionTemplateArguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        self.schedule_call("schedule_update_instruction_template", &arguments)
            .await
    }
    pub async fn schedule_show_instruction(
        &self,
        arguments: ScheduleShowInstructionArguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        self.schedule_call("schedule_show_instruction", &arguments)
            .await
    }
    pub async fn schedule_list_instructions(
        &self,
        arguments: ScheduleListInstructionsArguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        self.schedule_call("schedule_list_instructions", &arguments)
            .await
    }
    pub async fn schedule_list_instruction_revisions(
        &self,
        arguments: ScheduleListInstructionRevisionsArguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        self.schedule_call("schedule_list_instruction_revisions", &arguments)
            .await
    }
    pub async fn schedule_export(
        &self,
        arguments: ScheduleExportArguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        self.schedule_call("schedule_export", &arguments).await
    }
    pub async fn schedule_import(
        &self,
        arguments: ScheduleImportArguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        self.schedule_call("schedule_import", &arguments).await
    }
    pub async fn schedule_create(
        &self,
        arguments: ScheduleCreateArguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        self.schedule_call("schedule_create", &arguments).await
    }

    pub async fn schedule_list(
        &self,
        arguments: ScheduleListArguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        self.schedule_call("schedule_list", &arguments).await
    }

    pub async fn schedule_show(
        &self,
        arguments: ScheduleShowArguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        self.schedule_call("schedule_show", &arguments).await
    }

    pub async fn schedule_update_instruction(
        &self,
        arguments: ScheduleUpdateInstructionArguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        self.schedule_call("schedule_update_instruction", &arguments)
            .await
    }

    pub async fn schedule_update_timing(
        &self,
        arguments: ScheduleUpdateTimingArguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        self.schedule_call("schedule_update_timing", &arguments)
            .await
    }
    pub async fn schedule_update_timeout(
        &self,
        arguments: ScheduleUpdateTimeoutArguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        self.schedule_call("schedule_update_timeout", &arguments)
            .await
    }

    pub async fn schedule_disable(
        &self,
        arguments: ScheduleChangeArguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        self.schedule_call("schedule_disable", &arguments).await
    }

    pub async fn schedule_enable(
        &self,
        arguments: ScheduleChangeArguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        self.schedule_call("schedule_enable", &arguments).await
    }

    pub async fn schedule_runs_list(
        &self,
        arguments: ScheduleRunsListArguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        self.schedule_call("schedule_runs_list", &arguments).await
    }

    pub async fn schedule_run_show(
        &self,
        arguments: ScheduleRunShowArguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        self.schedule_call("schedule_run_show", &arguments).await
    }

    async fn schedule_call<Arguments: Serialize>(
        &self,
        tool: &str,
        arguments: &Arguments,
    ) -> Result<ScheduleToolResult<ScheduleAnswer>, ClientError> {
        let arguments = serde_json::to_value(arguments)
            .map_err(|_| ClientError::InvalidRequest("invalid schedule tool arguments"))?;
        match self
            .connection
            .answer_with_timeout(
                McpEndpoint::Coordination,
                tool,
                arguments,
                DEFAULT_CALL_TIMEOUT,
            )
            .await?
        {
            ToolAnswer::Success(value) => serde_json::from_value(value)
                .map_err(|_| ClientError::Protocol("invalid schedule tool result")),
            ToolAnswer::Failure(value) => ScheduleToolResult::<ScheduleAnswer>::deserialize(&value)
                .map_err(|_| rejection_from_tool_failure(value)),
        }
    }
}
