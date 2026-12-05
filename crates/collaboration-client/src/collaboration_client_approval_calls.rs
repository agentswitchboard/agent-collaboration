#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Typed calls to coordination's parent-session approval tools (`approvals/DEL-15`). They run
//! as the client's caller session: the Router refuses them unless the client presents that
//! session's Hop 1 bearer token.

use collaboration_protocol::McpEndpoint;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use switchboard_coordination_ports::approval_tools::{
    ApprovalDecideArguments, ApprovalListArguments, ApprovalPassOnArguments,
    ApprovalReadArguments, ApprovalToolResult, DecideApprovalAsSessionReply,
    ListApprovalsForSessionReply, PassOnApprovalReply, ReadApprovalForSessionReply,
};

use super::{ClientError, CollaborationClient};
use crate::api_connection::{DEFAULT_CALL_TIMEOUT, ToolAnswer, rejection_from_tool_failure};

impl CollaborationClient {
    pub async fn approval_list(
        &self,
        arguments: ApprovalListArguments,
    ) -> Result<ApprovalToolResult<ListApprovalsForSessionReply>, ClientError> {
        self.approval_call("approval_list", &arguments).await
    }

    pub async fn approval_read(
        &self,
        arguments: ApprovalReadArguments,
    ) -> Result<ApprovalToolResult<ReadApprovalForSessionReply>, ClientError> {
        self.approval_call("approval_read", &arguments).await
    }

    pub async fn approval_decide(
        &self,
        arguments: ApprovalDecideArguments,
    ) -> Result<ApprovalToolResult<DecideApprovalAsSessionReply>, ClientError> {
        self.approval_call("approval_decide", &arguments).await
    }

    pub async fn approval_pass_on(
        &self,
        arguments: ApprovalPassOnArguments,
    ) -> Result<ApprovalToolResult<PassOnApprovalReply>, ClientError> {
        self.approval_call("approval_pass_on", &arguments).await
    }

    /// One approval tool call: its typed result, its typed refusal, or the gate's own
    /// structured refusal as a rejection.
    async fn approval_call<Arguments: Serialize, Reply: DeserializeOwned>(
        &self,
        tool: &str,
        arguments: &Arguments,
    ) -> Result<ApprovalToolResult<Reply>, ClientError> {
        let arguments = serde_json::to_value(arguments)
            .map_err(|_| ClientError::InvalidRequest("invalid approval tool arguments"))?;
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
                .map_err(|_| ClientError::Protocol("invalid approval tool result")),
            ToolAnswer::Failure(value) => ApprovalToolResult::<Reply>::deserialize(&value)
                .map_err(|_| rejection_from_tool_failure(value)),
        }
    }
}
