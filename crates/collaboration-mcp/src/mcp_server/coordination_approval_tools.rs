#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Parent-session approval tools served on the coordination endpoint (`approvals/DEL-15`).
//!
//! `call_tool` admits these tools only for a verified Hop 1 session caller, on both the
//! loopback and owner-socket listeners, before anything here runs; a bearer for a different
//! session is refused there as a caller mismatch, and an invalid or revoked bearer never
//! reaches dispatch (HTTP 401).

use super::{
    CallToolResult, CollaborationMcpServer, McpToolOutput, Parameters, tool, tool_router,
    validation_failure,
};
use rmcp::{handler::server::tool::schema_for_type, model::ContentBlock, schemars};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::Value;
use switchboard_coordination_ports::approval_tools::{
    APPROVAL_DECIDE_DESCRIPTION, APPROVAL_LIST_DESCRIPTION, APPROVAL_PASS_ON_DESCRIPTION,
    APPROVAL_READ_DESCRIPTION, ApprovalDecideArguments, ApprovalListArguments,
    ApprovalPassOnArguments, ApprovalReadArguments, ApprovalToolRefusal, ApprovalToolResult,
    DecideApprovalAsSessionReply, ListApprovalsForSessionReply, PassOnApprovalReply,
    ReadApprovalForSessionReply, SessionId, approval_decide_text, approval_list_text,
    approval_pass_on_text, approval_read_text,
};

/// Every tool this module serves; `call_tool` gates exactly these on a verified Hop 1 caller.
pub(super) fn is_approval_tool(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "approval_list" | "approval_read" | "approval_decide" | "approval_pass_on"
    )
}

#[tool_router(router = approval_tool_router, vis = "pub(super)")]
impl CollaborationMcpServer {
    #[tool(name = "approval_list", description = APPROVAL_LIST_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<ApprovalToolResult<ListApprovalsForSessionReply>>>())]
    async fn approval_list(
        &self,
        Parameters(input): Parameters<DecodedApprovalInput<ApprovalListArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.approvals();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.list(&caller, arguments).await
        }
        .await
        .into();
        approval_result(&result, approval_list_text(&result))
    }

    #[tool(name = "approval_read", description = APPROVAL_READ_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<ApprovalToolResult<ReadApprovalForSessionReply>>>())]
    async fn approval_read(
        &self,
        Parameters(input): Parameters<DecodedApprovalInput<ApprovalReadArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.approvals();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.read(&caller, arguments).await
        }
        .await
        .into();
        approval_result(&result, approval_read_text(&result))
    }

    #[tool(name = "approval_decide", description = APPROVAL_DECIDE_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<ApprovalToolResult<DecideApprovalAsSessionReply>>>())]
    async fn approval_decide(
        &self,
        Parameters(input): Parameters<DecodedApprovalInput<ApprovalDecideArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.approvals();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.decide(&caller, arguments).await
        }
        .await
        .into();
        approval_result(&result, approval_decide_text(&result))
    }

    #[tool(name = "approval_pass_on", description = APPROVAL_PASS_ON_DESCRIPTION, output_schema = schema_for_type::<McpToolOutput<ApprovalToolResult<PassOnApprovalReply>>>())]
    async fn approval_pass_on(
        &self,
        Parameters(input): Parameters<DecodedApprovalInput<ApprovalPassOnArguments>>,
    ) -> CallToolResult {
        let result = async {
            let arguments = input.0?;
            let operations = self.application.approvals();
            let caller = operations
                .admit_caller(arguments.caller_session_id.clone())
                .await?;
            operations.pass_on(&caller, arguments).await
        }
        .await
        .into();
        approval_result(&result, approval_pass_on_text(&result))
    }
}

/// Central's domain outcomes, including `notVisible` and `operationConflict`, are answers; a
/// refusal before Central decided is a tool error, so a harness never reads it as a verdict.
fn approval_result<Reply: Serialize>(
    result: &ApprovalToolResult<Reply>,
    text: String,
) -> CallToolResult {
    let Ok(structured) = serde_json::to_value(result) else {
        return validation_failure(&ApprovalToolRefusal::UnexpectedReply.to_string());
    };
    let mut output = match result {
        ApprovalToolResult::Returned(_) => CallToolResult::structured(structured),
        ApprovalToolResult::Refused(_) => CallToolResult::structured_error(structured),
    };
    output.content = vec![ContentBlock::text(text)];
    output
}

struct DecodedApprovalInput<Arguments>(Result<Arguments, ApprovalToolRefusal>);

impl<Arguments: schemars::JsonSchema> schemars::JsonSchema for DecodedApprovalInput<Arguments> {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        Arguments::schema_name()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        Arguments::json_schema(generator)
    }
}

impl<'de, Arguments: DeserializeOwned> Deserialize<'de> for DecodedApprovalInput<Arguments> {
    fn deserialize<Decoder: Deserializer<'de>>(decoder: Decoder) -> Result<Self, Decoder::Error> {
        let input = Value::deserialize(decoder)?;
        Ok(Self(Arguments::deserialize(&input).map_err(|_| {
            if input
                .get("callerSessionId")
                .is_some_and(|caller| Option::<SessionId>::deserialize(caller).is_err())
            {
                ApprovalToolRefusal::InvalidCaller
            } else {
                ApprovalToolRefusal::InvalidArguments
            }
        })))
    }
}

#[cfg(test)]
#[path = "coordination_approval_tools_test.rs"]
mod tests;
