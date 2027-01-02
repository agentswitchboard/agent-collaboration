#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Wake tools served on the coordination endpoint.

use rmcp::{handler::server::tool::schema_for_type, model::ContentBlock, schemars};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::Value;
use switchboard_coordination_ports::wake_tools::{
    FirstFireAnswer, SessionId, WAKE_CANCEL_DESCRIPTION, WAKE_DELIVERY_DISCARD_DESCRIPTION,
    WAKE_DELIVERY_LIST_DESCRIPTION, WAKE_DELIVERY_RECONCILE_DESCRIPTION,
    WAKE_DELIVERY_SHOW_DESCRIPTION, WAKE_DISCARD_DELIVERY_DESCRIPTION, WAKE_LIST_DESCRIPTION,
    WAKE_OPERATION_SHOW_DESCRIPTION, WAKE_PAUSE_DESCRIPTION, WAKE_RESUME_DESCRIPTION,
    WAKE_RETRY_DELIVERY_DESCRIPTION, WAKE_SEND_DESCRIPTION, WAKE_SHOW_DESCRIPTION,
    WAKE_WAIT_FIRST_FIRE_DESCRIPTION, WakeAnswer, WakeDeliveryListArguments,
    WakeDeliveryShowArguments, WakeDeliveryWriteArguments, WakeLifecycleArguments,
    WakeListArguments, WakeOperationShowArguments, WakeSendArguments, WakeShowArguments,
    WakeToolRefusal, WakeToolResult, WakeWaitFirstFireArguments, first_fire_text, wake_answer_text,
};

use super::{
    CallToolResult, CollaborationMcpServer, McpToolOutput, Parameters, tool, tool_router,
    validation_failure,
};

#[tool_router(router = wake_tool_router, vis = "pub(super)")]
impl CollaborationMcpServer {
    #[tool(name = "wake_send", description = WAKE_SEND_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<WakeToolResult<WakeAnswer>>>())]
    async fn wake_send(
        &self,
        Parameters(input): Parameters<DecodedWakeInput<WakeSendArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.wakes();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.send(&caller, arguments).await
        }
        .await
        .into();
        wake_result(&result, wake_answer_text(&result))
    }

    #[tool(name = "wake_list", description = WAKE_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<WakeToolResult<WakeAnswer>>>())]
    async fn wake_list(
        &self,
        Parameters(input): Parameters<DecodedWakeInput<WakeListArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.wakes();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.list(&caller, arguments).await
        }
        .await
        .into();
        wake_result(&result, wake_answer_text(&result))
    }

    #[tool(name = "wake_show", description = WAKE_SHOW_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<WakeToolResult<WakeAnswer>>>())]
    async fn wake_show(
        &self,
        Parameters(input): Parameters<DecodedWakeInput<WakeShowArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.wakes();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.show(&caller, arguments).await
        }
        .await
        .into();
        wake_result(&result, wake_answer_text(&result))
    }

    #[tool(name = "wake_cancel", description = WAKE_CANCEL_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<WakeToolResult<WakeAnswer>>>())]
    async fn wake_cancel(
        &self,
        Parameters(input): Parameters<DecodedWakeInput<WakeLifecycleArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.wakes();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.cancel(&caller, arguments).await
        }
        .await
        .into();
        wake_result(&result, wake_answer_text(&result))
    }

    #[tool(name = "wake_pause", description = WAKE_PAUSE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<WakeToolResult<WakeAnswer>>>())]
    async fn wake_pause(
        &self,
        Parameters(input): Parameters<DecodedWakeInput<WakeLifecycleArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.wakes();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.pause(&caller, arguments).await
        }
        .await
        .into();
        wake_result(&result, wake_answer_text(&result))
    }

    #[tool(name = "wake_resume", description = WAKE_RESUME_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<WakeToolResult<WakeAnswer>>>())]
    async fn wake_resume(
        &self,
        Parameters(input): Parameters<DecodedWakeInput<WakeLifecycleArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.wakes();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.resume(&caller, arguments).await
        }
        .await
        .into();
        wake_result(&result, wake_answer_text(&result))
    }

    #[tool(name = "wake_delivery_list", description = WAKE_DELIVERY_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<WakeToolResult<WakeAnswer>>>())]
    async fn wake_delivery_list(
        &self,
        Parameters(input): Parameters<DecodedWakeInput<WakeDeliveryListArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.wakes();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.delivery_list(&caller, arguments).await
        }
        .await
        .into();
        wake_result(&result, wake_answer_text(&result))
    }

    #[tool(name = "wake_delivery_show", description = WAKE_DELIVERY_SHOW_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<WakeToolResult<WakeAnswer>>>())]
    async fn wake_delivery_show(
        &self,
        Parameters(input): Parameters<DecodedWakeInput<WakeDeliveryShowArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.wakes();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.delivery_show(&caller, arguments).await
        }
        .await
        .into();
        wake_result(&result, wake_answer_text(&result))
    }

    #[tool(name = "wake_delivery_reconcile", description = WAKE_DELIVERY_RECONCILE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<WakeToolResult<WakeAnswer>>>())]
    async fn wake_delivery_reconcile(
        &self,
        Parameters(input): Parameters<DecodedWakeInput<WakeDeliveryWriteArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.wakes();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.delivery_reconcile(&caller, arguments).await
        }
        .await
        .into();
        wake_result(&result, wake_answer_text(&result))
    }

    #[tool(name = "wake_delivery_discard", description = WAKE_DELIVERY_DISCARD_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<WakeToolResult<WakeAnswer>>>())]
    async fn wake_delivery_discard(
        &self,
        Parameters(input): Parameters<DecodedWakeInput<WakeDeliveryWriteArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.wakes();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.delivery_discard(&caller, arguments).await
        }
        .await
        .into();
        wake_result(&result, wake_answer_text(&result))
    }

    #[tool(name = "wake_retry_delivery", description = WAKE_RETRY_DELIVERY_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<WakeToolResult<WakeAnswer>>>())]
    async fn wake_retry_delivery(
        &self,
        Parameters(input): Parameters<DecodedWakeInput<WakeDeliveryWriteArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.wakes();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.retry_delivery(&caller, arguments).await
        }
        .await
        .into();
        wake_result(&result, wake_answer_text(&result))
    }

    #[tool(name = "wake_discard_delivery", description = WAKE_DISCARD_DELIVERY_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<WakeToolResult<WakeAnswer>>>())]
    async fn wake_discard_delivery(
        &self,
        Parameters(input): Parameters<DecodedWakeInput<WakeDeliveryWriteArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.wakes();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.discard_delivery(&caller, arguments).await
        }
        .await
        .into();
        wake_result(&result, wake_answer_text(&result))
    }

    #[tool(name = "wake_operation_show", description = WAKE_OPERATION_SHOW_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<WakeToolResult<WakeAnswer>>>())]
    async fn wake_operation_show(
        &self,
        Parameters(input): Parameters<DecodedWakeInput<WakeOperationShowArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.wakes();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.operation_show(&caller, arguments).await
        }
        .await
        .into();
        wake_result(&result, wake_answer_text(&result))
    }

    #[tool(name = "wake_wait_first_fire", description = WAKE_WAIT_FIRST_FIRE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<WakeToolResult<FirstFireAnswer>>>())]
    async fn wake_wait_first_fire(
        &self,
        Parameters(input): Parameters<DecodedWakeInput<WakeWaitFirstFireArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.wakes();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.wait_first_fire(&caller, arguments).await
        }
        .await
        .into();
        wake_result(&result, first_fire_text(&result))
    }
}

fn wake_result<Answer: Serialize>(result: &WakeToolResult<Answer>, text: String) -> CallToolResult {
    let Ok(structured) = serde_json::to_value(result) else {
        return validation_failure(&WakeToolRefusal::UnexpectedReply.to_string());
    };
    let mut output = if matches!(
        result,
        WakeToolResult::Refused(
            WakeToolRefusal::NoCentralLink
                | WakeToolRefusal::SessionNotAdmitted
                | WakeToolRefusal::Front(_)
                | WakeToolRefusal::CentralBusy
                | WakeToolRefusal::WaitLineDeadline
                | WakeToolRefusal::LinkChanged
                | WakeToolRefusal::RunRetired
                | WakeToolRefusal::TransportUnavailable
                | WakeToolRefusal::AnswerLost(_)
        )
    ) {
        CallToolResult::structured_error(structured)
    } else {
        CallToolResult::structured(structured)
    };
    output.content = vec![ContentBlock::text(text)];
    output
}

struct DecodedWakeInput<Arguments>(Result<Arguments, WakeToolRefusal>);

impl<Arguments: schemars::JsonSchema> schemars::JsonSchema for DecodedWakeInput<Arguments> {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        Arguments::schema_name()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        Arguments::json_schema(generator)
    }
}

impl<'de, Arguments: DeserializeOwned> Deserialize<'de> for DecodedWakeInput<Arguments> {
    fn deserialize<Decoder: Deserializer<'de>>(decoder: Decoder) -> Result<Self, Decoder::Error> {
        let input = Value::deserialize(decoder)?;
        Ok(Self(Arguments::deserialize(&input).map_err(|_| {
            if input
                .get("callerSessionId")
                .is_some_and(|caller| Option::<SessionId>::deserialize(caller).is_err())
            {
                WakeToolRefusal::InvalidCaller
            } else {
                WakeToolRefusal::InvalidArguments
            }
        })))
    }
}

#[cfg(test)]
#[path = "wake_tools_test.rs"]
mod tests;
