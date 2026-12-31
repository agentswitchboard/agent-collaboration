#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Schedule tools served on the coordination endpoint.

use super::{
    CallToolResult, CollaborationMcpServer, McpToolOutput, Parameters, tool, tool_router,
    validation_failure,
};
use rmcp::{handler::server::tool::schema_for_type, model::ContentBlock, schemars};
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_json::Value;
use switchboard_coordination_ports::schedule_tools::{
    SCHEDULE_CREATE_DESCRIPTION, SCHEDULE_DISABLE_DESCRIPTION, SCHEDULE_ENABLE_DESCRIPTION,
    SCHEDULE_LIST_DESCRIPTION, SCHEDULE_RUN_SHOW_DESCRIPTION, SCHEDULE_RUNS_LIST_DESCRIPTION,
    SCHEDULE_SHOW_DESCRIPTION, SCHEDULE_UPDATE_INSTRUCTION_DESCRIPTION,
    SCHEDULE_UPDATE_TIMEOUT_DESCRIPTION, ScheduleAnswer, ScheduleChangeArguments,
    ScheduleCreateArguments, ScheduleListArguments, ScheduleRunShowArguments,
    ScheduleRunsListArguments, ScheduleShowArguments, ScheduleToolRefusal, ScheduleToolResult,
    ScheduleUpdateInstructionArguments, ScheduleUpdateTimeoutArguments, SessionId,
    schedule_answer_text,
};

#[tool_router(router = schedule_tool_router, vis = "pub(super)")]
impl CollaborationMcpServer {
    #[tool(name = "schedule_create", description = SCHEDULE_CREATE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<ScheduleToolResult<ScheduleAnswer>>>())]
    async fn schedule_create(
        &self,
        Parameters(input): Parameters<DecodedScheduleInput<ScheduleCreateArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.schedules();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.create(&caller, arguments).await
        }
        .await
        .into();
        schedule_result(&result, schedule_answer_text(&result))
    }

    #[tool(name = "schedule_list", description = SCHEDULE_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<ScheduleToolResult<ScheduleAnswer>>>())]
    async fn schedule_list(
        &self,
        Parameters(input): Parameters<DecodedScheduleInput<ScheduleListArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.schedules();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.list(&caller, arguments).await
        }
        .await
        .into();
        schedule_result(&result, schedule_answer_text(&result))
    }

    #[tool(name = "schedule_show", description = SCHEDULE_SHOW_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<ScheduleToolResult<ScheduleAnswer>>>())]
    async fn schedule_show(
        &self,
        Parameters(input): Parameters<DecodedScheduleInput<ScheduleShowArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.schedules();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.show(&caller, arguments).await
        }
        .await
        .into();
        schedule_result(&result, schedule_answer_text(&result))
    }

    #[tool(name = "schedule_update_instruction", description = SCHEDULE_UPDATE_INSTRUCTION_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<ScheduleToolResult<ScheduleAnswer>>>())]
    async fn schedule_update_instruction(
        &self,
        Parameters(input): Parameters<DecodedScheduleInput<ScheduleUpdateInstructionArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.schedules();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.update_instruction(&caller, arguments).await
        }
        .await
        .into();
        schedule_result(&result, schedule_answer_text(&result))
    }

    #[tool(name = "schedule_update_timeout", description = SCHEDULE_UPDATE_TIMEOUT_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<ScheduleToolResult<ScheduleAnswer>>>())]
    async fn schedule_update_timeout(
        &self,
        Parameters(input): Parameters<DecodedScheduleInput<ScheduleUpdateTimeoutArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.schedules();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.update_timeout(&caller, arguments).await
        }
        .await
        .into();
        schedule_result(&result, schedule_answer_text(&result))
    }

    #[tool(name = "schedule_disable", description = SCHEDULE_DISABLE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<ScheduleToolResult<ScheduleAnswer>>>())]
    async fn schedule_disable(
        &self,
        Parameters(input): Parameters<DecodedScheduleInput<ScheduleChangeArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.schedules();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.disable(&caller, arguments).await
        }
        .await
        .into();
        schedule_result(&result, schedule_answer_text(&result))
    }

    #[tool(name = "schedule_enable", description = SCHEDULE_ENABLE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<ScheduleToolResult<ScheduleAnswer>>>())]
    async fn schedule_enable(
        &self,
        Parameters(input): Parameters<DecodedScheduleInput<ScheduleChangeArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.schedules();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.enable(&caller, arguments).await
        }
        .await
        .into();
        schedule_result(&result, schedule_answer_text(&result))
    }

    #[tool(name = "schedule_runs_list", description = SCHEDULE_RUNS_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<ScheduleToolResult<ScheduleAnswer>>>())]
    async fn schedule_runs_list(
        &self,
        Parameters(input): Parameters<DecodedScheduleInput<ScheduleRunsListArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.schedules();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.runs_list(&caller, arguments).await
        }
        .await
        .into();
        schedule_result(&result, schedule_answer_text(&result))
    }

    #[tool(name = "schedule_run_show", description = SCHEDULE_RUN_SHOW_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<ScheduleToolResult<ScheduleAnswer>>>())]
    async fn schedule_run_show(
        &self,
        Parameters(input): Parameters<DecodedScheduleInput<ScheduleRunShowArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.schedules();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.run_show(&caller, arguments).await
        }
        .await
        .into();
        schedule_result(&result, schedule_answer_text(&result))
    }
}

fn schedule_result(result: &ScheduleToolResult<ScheduleAnswer>, text: String) -> CallToolResult {
    let Ok(structured) = serde_json::to_value(result) else {
        return validation_failure(&ScheduleToolRefusal::UnexpectedReply.to_string());
    };
    let mut output = if matches!(
        result,
        ScheduleToolResult::Refused(
            ScheduleToolRefusal::NoCentralLink
                | ScheduleToolRefusal::SessionNotAdmitted
                | ScheduleToolRefusal::Front(_)
                | ScheduleToolRefusal::CentralBusy
                | ScheduleToolRefusal::WaitLineDeadline
                | ScheduleToolRefusal::LinkChanged
                | ScheduleToolRefusal::RunRetired
                | ScheduleToolRefusal::TransportUnavailable
                | ScheduleToolRefusal::AnswerLost(_)
        )
    ) {
        CallToolResult::structured_error(structured)
    } else {
        CallToolResult::structured(structured)
    };
    output.content = vec![ContentBlock::text(text)];
    output
}

struct DecodedScheduleInput<Arguments>(Result<Arguments, ScheduleToolRefusal>);

impl<Arguments: schemars::JsonSchema> schemars::JsonSchema for DecodedScheduleInput<Arguments> {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        Arguments::schema_name()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        Arguments::json_schema(generator)
    }
}

impl<'de, Arguments: DeserializeOwned> Deserialize<'de> for DecodedScheduleInput<Arguments> {
    fn deserialize<Decoder: Deserializer<'de>>(decoder: Decoder) -> Result<Self, Decoder::Error> {
        let input = Value::deserialize(decoder)?;
        Ok(Self(Arguments::deserialize(&input).map_err(|_| {
            if input
                .get("callerSessionId")
                .is_some_and(|caller| Option::<SessionId>::deserialize(caller).is_err())
            {
                ScheduleToolRefusal::InvalidCaller
            } else {
                ScheduleToolRefusal::InvalidArguments
            }
        })))
    }
}

#[cfg(test)]
#[path = "coordination_schedule_tools_test.rs"]
mod tests;
