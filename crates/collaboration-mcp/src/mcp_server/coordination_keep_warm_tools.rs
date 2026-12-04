#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! D99 prompt-cache keep-warm tools served on the coordination endpoint.
use super::{
    CallToolResult, CollaborationMcpServer, McpToolOutput, Parameters, tool, tool_router,
    validation_failure,
};
use rmcp::{handler::server::tool::schema_for_type, model::ContentBlock, schemars};
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_json::Value;
use switchboard_coordination_ports::keep_warm_tools::{
    KEEP_WARM_CLEAR_DESCRIPTION, KEEP_WARM_EFFECTIVE_DESCRIPTION, KEEP_WARM_LIST_DESCRIPTION,
    KEEP_WARM_SET_DESCRIPTION, KeepWarmAnswer, KeepWarmClearArguments, KeepWarmEffectiveArguments,
    KeepWarmListArguments, KeepWarmSetArguments, KeepWarmToolRefusal, KeepWarmToolResult,
    keep_warm_answer_text,
};

#[tool_router(router = keep_warm_tool_router, vis = "pub(super)")]
impl CollaborationMcpServer {
    #[tool(name = "keep_warm_set", description = KEEP_WARM_SET_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<KeepWarmToolResult<KeepWarmAnswer>>>())]
    async fn keep_warm_set(
        &self,
        Parameters(input): Parameters<DecodedKeepWarmInput<KeepWarmSetArguments>>,
    ) -> CallToolResult {
        let result: KeepWarmToolResult<KeepWarmAnswer> = match input.0 {
            Ok(arguments) => self.application.keep_warm().set(arguments).await.into(),
            Err(refusal) => Err(refusal).into(),
        };
        keep_warm_result(&result, keep_warm_answer_text(&result))
    }

    #[tool(name = "keep_warm_clear", description = KEEP_WARM_CLEAR_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<KeepWarmToolResult<KeepWarmAnswer>>>())]
    async fn keep_warm_clear(
        &self,
        Parameters(input): Parameters<DecodedKeepWarmInput<KeepWarmClearArguments>>,
    ) -> CallToolResult {
        let result: KeepWarmToolResult<KeepWarmAnswer> = match input.0 {
            Ok(arguments) => self.application.keep_warm().clear(arguments).await.into(),
            Err(refusal) => Err(refusal).into(),
        };
        keep_warm_result(&result, keep_warm_answer_text(&result))
    }

    #[tool(name = "keep_warm_list", description = KEEP_WARM_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<KeepWarmToolResult<KeepWarmAnswer>>>())]
    async fn keep_warm_list(
        &self,
        Parameters(input): Parameters<DecodedKeepWarmInput<KeepWarmListArguments>>,
    ) -> CallToolResult {
        let result: KeepWarmToolResult<KeepWarmAnswer> = match input.0 {
            Ok(arguments) => self.application.keep_warm().list(arguments).await.into(),
            Err(refusal) => Err(refusal).into(),
        };
        keep_warm_result(&result, keep_warm_answer_text(&result))
    }

    #[tool(name = "keep_warm_effective", description = KEEP_WARM_EFFECTIVE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<KeepWarmToolResult<KeepWarmAnswer>>>())]
    async fn keep_warm_effective(
        &self,
        Parameters(input): Parameters<DecodedKeepWarmInput<KeepWarmEffectiveArguments>>,
    ) -> CallToolResult {
        let result: KeepWarmToolResult<KeepWarmAnswer> = match input.0 {
            Ok(arguments) => self
                .application
                .keep_warm()
                .effective(arguments)
                .await
                .into(),
            Err(refusal) => Err(refusal).into(),
        };
        keep_warm_result(&result, keep_warm_answer_text(&result))
    }
}

fn keep_warm_result(result: &KeepWarmToolResult<KeepWarmAnswer>, text: String) -> CallToolResult {
    let Ok(structured) = serde_json::to_value(result) else {
        return validation_failure("Could not serialize keep-warm tool result.");
    };
    let mut output = if matches!(
        result,
        KeepWarmToolResult::Refused(
            KeepWarmToolRefusal::NoCentralLink {}
                | KeepWarmToolRefusal::TransportUnavailable {}
                | KeepWarmToolRefusal::AnswerLost {}
        )
    ) {
        CallToolResult::structured_error(structured)
    } else {
        CallToolResult::structured(structured)
    };
    output.content = vec![ContentBlock::text(text)];
    output
}

struct DecodedKeepWarmInput<Arguments>(Result<Arguments, KeepWarmToolRefusal>);

impl<Arguments: schemars::JsonSchema> schemars::JsonSchema for DecodedKeepWarmInput<Arguments> {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        Arguments::schema_name()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        Arguments::json_schema(generator)
    }
}

impl<'de, Arguments: DeserializeOwned> Deserialize<'de> for DecodedKeepWarmInput<Arguments> {
    fn deserialize<Decoder: Deserializer<'de>>(decoder: Decoder) -> Result<Self, Decoder::Error> {
        let input = Value::deserialize(decoder)?;
        Ok(Self(Arguments::deserialize(&input).map_err(|error| {
            KeepWarmToolRefusal::InvalidArguments {
                detail: error.to_string(),
            }
        })))
    }
}
