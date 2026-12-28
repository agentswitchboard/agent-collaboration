#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Prompt-cache keep-warm tools served on `/mcp/coordination`.
use super::{
    CallToolResult, CollaborationMcpServer, McpToolOutput, Parameters, tool, tool_router,
    validation_failure,
};
use rmcp::{handler::server::tool::schema_for_type, model::ContentBlock, schemars};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::Value;
use switchboard_coordination_ports::keep_warm_tools::{
    KEEP_WARM_CLEAR_DESCRIPTION, KEEP_WARM_EFFECTIVE_DESCRIPTION, KEEP_WARM_LIST_DESCRIPTION,
    KEEP_WARM_SET_DESCRIPTION, KEEP_WARM_TOGGLE_DESCRIPTION, KeepWarmClearArguments,
    KeepWarmClearOutput, KeepWarmEffectiveArguments, KeepWarmEffectiveOutput,
    KeepWarmListArguments, KeepWarmListOutput, KeepWarmSetArguments, KeepWarmSetOutput,
    KeepWarmToggleArguments, KeepWarmToggleOutput, KeepWarmToolRefusal, KeepWarmToolResult,
    keep_warm_clear_text, keep_warm_effective_text, keep_warm_list_text, keep_warm_set_text,
    keep_warm_toggle_text,
};

#[tool_router(router = keep_warm_tool_router, vis = "pub(super)")]
impl CollaborationMcpServer {
    #[tool(name = "keep_warm_set", description = KEEP_WARM_SET_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<KeepWarmToolResult<KeepWarmSetOutput>>>())]
    async fn keep_warm_set(
        &self,
        Parameters(input): Parameters<DecodedKeepWarmInput<KeepWarmSetArguments>>,
    ) -> CallToolResult {
        let result = async {
            if !self.trust.is_owner_socket() {
                return Err(KeepWarmToolRefusal::OwnerSocketRequired {});
            }
            let arguments = input.0?;
            let operations = self.application.keep_warm();
            let caller = operations
                .admit_caller(Some(arguments.caller_session_id.clone()))
                .await?;
            operations.set(&caller, arguments).await
        }
        .await
        .into();
        keep_warm_result(&result, keep_warm_set_text(&result))
    }

    #[tool(name = "keep_warm_clear", description = KEEP_WARM_CLEAR_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<KeepWarmToolResult<KeepWarmClearOutput>>>())]
    async fn keep_warm_clear(
        &self,
        Parameters(input): Parameters<DecodedKeepWarmInput<KeepWarmClearArguments>>,
    ) -> CallToolResult {
        let result = async {
            if !self.trust.is_owner_socket() {
                return Err(KeepWarmToolRefusal::OwnerSocketRequired {});
            }
            let arguments = input.0?;
            let operations = self.application.keep_warm();
            let caller = operations
                .admit_caller(Some(arguments.caller_session_id.clone()))
                .await?;
            operations.clear(&caller, arguments).await
        }
        .await
        .into();
        keep_warm_result(&result, keep_warm_clear_text(&result))
    }

    #[tool(name = "keep_warm_list", description = KEEP_WARM_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<KeepWarmToolResult<KeepWarmListOutput>>>())]
    async fn keep_warm_list(
        &self,
        Parameters(input): Parameters<DecodedKeepWarmInput<KeepWarmListArguments>>,
    ) -> CallToolResult {
        let result = async {
            if !self.trust.is_owner_socket() {
                return Err(KeepWarmToolRefusal::OwnerSocketRequired {});
            }
            let arguments = input.0?;
            let operations = self.application.keep_warm();
            let caller = operations
                .admit_caller(Some(arguments.caller_session_id.clone()))
                .await?;
            operations.list(&caller, arguments).await
        }
        .await
        .into();
        keep_warm_result(&result, keep_warm_list_text(&result))
    }

    #[tool(name = "keep_warm_effective", description = KEEP_WARM_EFFECTIVE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<KeepWarmToolResult<KeepWarmEffectiveOutput>>>())]
    async fn keep_warm_effective(
        &self,
        Parameters(input): Parameters<DecodedKeepWarmInput<KeepWarmEffectiveArguments>>,
    ) -> CallToolResult {
        let result = async {
            if !self.trust.is_owner_socket() {
                return Err(KeepWarmToolRefusal::OwnerSocketRequired {});
            }
            let arguments = input.0?;
            let operations = self.application.keep_warm();
            let caller = operations
                .admit_caller(Some(arguments.caller_session_id.clone()))
                .await?;
            operations.effective(&caller, arguments).await
        }
        .await
        .into();
        keep_warm_result(&result, keep_warm_effective_text(&result))
    }

    /// A live session turns its own keep-warm on or off. Not owner-socket-only:
    /// the caller is bound by Hop 1 like every coordination tool, and Central
    /// applies the toggle to the session whose proof the Router presents.
    #[tool(name = "keep_warm_toggle", description = KEEP_WARM_TOGGLE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<KeepWarmToolResult<KeepWarmToggleOutput>>>())]
    async fn keep_warm_toggle(
        &self,
        Parameters(input): Parameters<DecodedKeepWarmInput<KeepWarmToggleArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.keep_warm();
            let caller = operations
                .admit_caller(Some(arguments.caller_session_id.clone()))
                .await?;
            operations.toggle(&caller, arguments).await
        }
        .await
        .into();
        keep_warm_result(&result, keep_warm_toggle_text(&result))
    }
}

struct DecodedKeepWarmInput<T>(Result<T, KeepWarmToolRefusal>);

impl<'de, T: DeserializeOwned> Deserialize<'de> for DecodedKeepWarmInput<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Ok(Self(serde_json::from_value(value).map_err(|error| {
            KeepWarmToolRefusal::InvalidArguments {
                detail: error.to_string(),
            }
        })))
    }
}

impl<T: schemars::JsonSchema> schemars::JsonSchema for DecodedKeepWarmInput<T> {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        T::schema_name()
    }

    fn schema_id() -> std::borrow::Cow<'static, str> {
        T::schema_id()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        T::json_schema(generator)
    }
}

fn keep_warm_result<T: Serialize>(result: &KeepWarmToolResult<T>, text: String) -> CallToolResult {
    let Ok(structured) = serde_json::to_value(result) else {
        return validation_failure("Keep-warm result could not be serialized.");
    };
    let mut call = match result {
        KeepWarmToolResult::Returned(_) => CallToolResult::structured(structured),
        KeepWarmToolResult::Refused(_) => CallToolResult::structured_error(structured),
    };
    call.content = vec![ContentBlock::text(text)];
    call
}

#[cfg(test)]
#[path = "coordination_keep_warm_tools_test.rs"]
mod tests;
