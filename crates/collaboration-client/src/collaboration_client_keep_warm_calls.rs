#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Typed client calls for Central prompt-cache keep-warm tools on `/mcp/coordination`.
use crate::api_connection::{DEFAULT_CALL_TIMEOUT, ToolAnswer, rejection_from_tool_failure};
use crate::{ClientError, CollaborationClient};
use collaboration_protocol::McpEndpoint;
use serde::{Serialize, de::DeserializeOwned};
use switchboard_coordination_ports::keep_warm_tools::{
    KeepWarmClearArguments, KeepWarmClearOutput, KeepWarmEffectiveArguments,
    KeepWarmEffectiveOutput, KeepWarmListArguments, KeepWarmListOutput, KeepWarmSetArguments,
    KeepWarmSetOutput, KeepWarmToggleArguments, KeepWarmToggleOutput, KeepWarmToolResult,
};

impl CollaborationClient {
    pub async fn keep_warm_set(
        &self,
        arguments: KeepWarmSetArguments,
    ) -> Result<KeepWarmToolResult<KeepWarmSetOutput>, ClientError> {
        self.call_keep_warm("keep_warm_set", &arguments).await
    }

    pub async fn keep_warm_clear(
        &self,
        arguments: KeepWarmClearArguments,
    ) -> Result<KeepWarmToolResult<KeepWarmClearOutput>, ClientError> {
        self.call_keep_warm("keep_warm_clear", &arguments).await
    }

    pub async fn keep_warm_list(
        &self,
        arguments: KeepWarmListArguments,
    ) -> Result<KeepWarmToolResult<KeepWarmListOutput>, ClientError> {
        self.call_keep_warm("keep_warm_list", &arguments).await
    }

    pub async fn keep_warm_effective(
        &self,
        arguments: KeepWarmEffectiveArguments,
    ) -> Result<KeepWarmToolResult<KeepWarmEffectiveOutput>, ClientError> {
        self.call_keep_warm("keep_warm_effective", &arguments).await
    }

    pub async fn keep_warm_toggle(
        &self,
        arguments: KeepWarmToggleArguments,
    ) -> Result<KeepWarmToolResult<KeepWarmToggleOutput>, ClientError> {
        self.call_keep_warm("keep_warm_toggle", &arguments).await
    }

    async fn call_keep_warm<A: Serialize, O: DeserializeOwned>(
        &self,
        tool: &str,
        arguments: &A,
    ) -> Result<KeepWarmToolResult<O>, ClientError> {
        let payload = serde_json::to_value(arguments)
            .map_err(|_| ClientError::InvalidRequest("invalid keep-warm arguments"))?;
        match self
            .connection
            .answer_with_timeout(
                McpEndpoint::Coordination,
                tool,
                payload,
                DEFAULT_CALL_TIMEOUT,
            )
            .await?
        {
            ToolAnswer::Success(value) => serde_json::from_value(value)
                .map_err(|_| ClientError::Protocol("invalid keep-warm response")),
            ToolAnswer::Failure(value) => {
                serde_json::from_value::<KeepWarmToolResult<O>>(value.clone())
                    .map_err(|_| rejection_from_tool_failure(value))
            }
        }
    }
}
