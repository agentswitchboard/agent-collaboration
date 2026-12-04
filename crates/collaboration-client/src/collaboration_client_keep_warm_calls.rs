#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Typed calls to coordination's D99 keep-warm tools.
use collaboration_protocol::McpEndpoint;
use serde::{Deserialize, Serialize};
use switchboard_coordination_ports::keep_warm_tools::{
    KeepWarmAnswer, KeepWarmClearArguments, KeepWarmEffectiveArguments, KeepWarmListArguments,
    KeepWarmSetArguments, KeepWarmToolResult,
};

use super::{ClientError, CollaborationClient};
use crate::api_connection::{DEFAULT_CALL_TIMEOUT, ToolAnswer, rejection_from_tool_failure};

impl CollaborationClient {
    pub async fn keep_warm_set(
        &self,
        arguments: KeepWarmSetArguments,
    ) -> Result<KeepWarmToolResult<KeepWarmAnswer>, ClientError> {
        self.keep_warm_call("keep_warm_set", &arguments).await
    }

    pub async fn keep_warm_clear(
        &self,
        arguments: KeepWarmClearArguments,
    ) -> Result<KeepWarmToolResult<KeepWarmAnswer>, ClientError> {
        self.keep_warm_call("keep_warm_clear", &arguments).await
    }

    pub async fn keep_warm_list(
        &self,
        arguments: KeepWarmListArguments,
    ) -> Result<KeepWarmToolResult<KeepWarmAnswer>, ClientError> {
        self.keep_warm_call("keep_warm_list", &arguments).await
    }

    pub async fn keep_warm_effective(
        &self,
        arguments: KeepWarmEffectiveArguments,
    ) -> Result<KeepWarmToolResult<KeepWarmAnswer>, ClientError> {
        self.keep_warm_call("keep_warm_effective", &arguments).await
    }

    async fn keep_warm_call<Arguments: Serialize>(
        &self,
        tool: &str,
        arguments: &Arguments,
    ) -> Result<KeepWarmToolResult<KeepWarmAnswer>, ClientError> {
        let arguments = serde_json::to_value(arguments)
            .map_err(|_| ClientError::InvalidRequest("invalid keep-warm tool arguments"))?;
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
                .map_err(|_| ClientError::Protocol("invalid keep-warm tool result")),
            ToolAnswer::Failure(value) => KeepWarmToolResult::<KeepWarmAnswer>::deserialize(&value)
                .map_err(|_| rejection_from_tool_failure(value)),
        }
    }
}
