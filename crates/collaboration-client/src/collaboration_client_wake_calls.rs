#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Typed calls to the coordination endpoint's wake tools.

use collaboration_protocol::McpEndpoint;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::time::Duration;
use switchboard_coordination_ports::wake_tools::{
    FirstFireAnswer, WakeAnswer, WakeDeliveryListArguments, WakeDeliveryShowArguments,
    WakeDeliveryWriteArguments, WakeLifecycleArguments, WakeListArguments,
    WakeOperationShowArguments, WakeSendArguments, WakeShowArguments, WakeToolResult,
    WakeWaitFirstFireArguments,
};

use super::{ClientError, CollaborationClient};
use crate::api_connection::{DEFAULT_CALL_TIMEOUT, ToolAnswer, rejection_from_tool_failure};

impl CollaborationClient {
    pub async fn wake_send(
        &self,
        arguments: WakeSendArguments,
    ) -> Result<WakeToolResult<WakeAnswer>, ClientError> {
        self.wake_call("wake_send", &arguments, DEFAULT_CALL_TIMEOUT)
            .await
    }

    pub async fn wake_list(
        &self,
        arguments: WakeListArguments,
    ) -> Result<WakeToolResult<WakeAnswer>, ClientError> {
        self.wake_call("wake_list", &arguments, DEFAULT_CALL_TIMEOUT)
            .await
    }

    pub async fn wake_show(
        &self,
        arguments: WakeShowArguments,
    ) -> Result<WakeToolResult<WakeAnswer>, ClientError> {
        self.wake_call("wake_show", &arguments, DEFAULT_CALL_TIMEOUT)
            .await
    }

    pub async fn wake_cancel(
        &self,
        arguments: WakeLifecycleArguments,
    ) -> Result<WakeToolResult<WakeAnswer>, ClientError> {
        self.wake_call("wake_cancel", &arguments, DEFAULT_CALL_TIMEOUT)
            .await
    }

    pub async fn wake_pause(
        &self,
        arguments: WakeLifecycleArguments,
    ) -> Result<WakeToolResult<WakeAnswer>, ClientError> {
        self.wake_call("wake_pause", &arguments, DEFAULT_CALL_TIMEOUT)
            .await
    }

    pub async fn wake_resume(
        &self,
        arguments: WakeLifecycleArguments,
    ) -> Result<WakeToolResult<WakeAnswer>, ClientError> {
        self.wake_call("wake_resume", &arguments, DEFAULT_CALL_TIMEOUT)
            .await
    }

    pub async fn wake_delivery_list(
        &self,
        arguments: WakeDeliveryListArguments,
    ) -> Result<WakeToolResult<WakeAnswer>, ClientError> {
        self.wake_call("wake_delivery_list", &arguments, DEFAULT_CALL_TIMEOUT)
            .await
    }

    pub async fn wake_delivery_show(
        &self,
        arguments: WakeDeliveryShowArguments,
    ) -> Result<WakeToolResult<WakeAnswer>, ClientError> {
        self.wake_call("wake_delivery_show", &arguments, DEFAULT_CALL_TIMEOUT)
            .await
    }

    pub async fn wake_delivery_reconcile(
        &self,
        arguments: WakeDeliveryWriteArguments,
    ) -> Result<WakeToolResult<WakeAnswer>, ClientError> {
        self.wake_call("wake_delivery_reconcile", &arguments, DEFAULT_CALL_TIMEOUT)
            .await
    }

    pub async fn wake_delivery_discard(
        &self,
        arguments: WakeDeliveryWriteArguments,
    ) -> Result<WakeToolResult<WakeAnswer>, ClientError> {
        self.wake_call("wake_delivery_discard", &arguments, DEFAULT_CALL_TIMEOUT)
            .await
    }

    pub async fn wake_retry_delivery(
        &self,
        arguments: WakeDeliveryWriteArguments,
    ) -> Result<WakeToolResult<WakeAnswer>, ClientError> {
        self.wake_call("wake_retry_delivery", &arguments, DEFAULT_CALL_TIMEOUT)
            .await
    }

    pub async fn wake_discard_delivery(
        &self,
        arguments: WakeDeliveryWriteArguments,
    ) -> Result<WakeToolResult<WakeAnswer>, ClientError> {
        self.wake_call("wake_discard_delivery", &arguments, DEFAULT_CALL_TIMEOUT)
            .await
    }

    pub async fn wake_operation_show(
        &self,
        arguments: WakeOperationShowArguments,
    ) -> Result<WakeToolResult<WakeAnswer>, ClientError> {
        self.wake_call("wake_operation_show", &arguments, DEFAULT_CALL_TIMEOUT)
            .await
    }

    pub async fn wake_wait_first_fire(
        &self,
        arguments: WakeWaitFirstFireArguments,
    ) -> Result<WakeToolResult<FirstFireAnswer>, ClientError> {
        let timeout =
            Duration::from_secs(u64::from(arguments.timeout_seconds.get()).saturating_add(30));
        self.wake_call("wake_wait_first_fire", &arguments, timeout)
            .await
    }

    async fn wake_call<Arguments: Serialize, Answer: DeserializeOwned>(
        &self,
        tool: &str,
        arguments: &Arguments,
        timeout: Duration,
    ) -> Result<WakeToolResult<Answer>, ClientError> {
        let arguments = serde_json::to_value(arguments)
            .map_err(|_| ClientError::InvalidRequest("invalid wake tool arguments"))?;
        match self
            .connection
            .answer_with_timeout(McpEndpoint::Coordination, tool, arguments, timeout)
            .await?
        {
            ToolAnswer::Success(value) => serde_json::from_value(value)
                .map_err(|_| ClientError::Protocol("invalid wake tool result")),
            ToolAnswer::Failure(value) => WakeToolResult::<Answer>::deserialize(&value)
                .map_err(|_| rejection_from_tool_failure(value)),
        }
    }
}
