#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The approval tools' inputs as `/mcp/coordination` and `agent-collaboration approval ...`
//! receive them: the caller's reported session beside each call's own fields. A missing
//! `operationId` on a write is minted by the application, once, before the write leaves the
//! Router, and every lost write names the id it was sent with.
use approval_request_protocol::{
    ApprovalRequestId, DecideApprovalAsSessionRequest, PassOnApprovalRequest, ProviderAnswer,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::SessionId;

use super::ApprovalOperationId;

/// `approval_list`: one page of the requests waiting for the caller.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalListArguments {
    pub caller_session_id: Option<SessionId>,
    /// The `next` of the previous page; omitted for the first page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<ApprovalRequestId>,
}

/// `approval_read`: one request the caller may see.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalReadArguments {
    pub caller_session_id: Option<SessionId>,
    pub request_id: ApprovalRequestId,
}

/// `approval_decide`: the caller's answer. A parent answers with one offered option or a
/// question's answer; it can never answer an unproven call, which only a person decides.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalDecideArguments {
    pub caller_session_id: Option<SessionId>,
    pub request_id: ApprovalRequestId,
    pub answer: ProviderAnswer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<ApprovalOperationId>,
}

impl ApprovalDecideArguments {
    /// The call with its operation id: the caller's own, or `mint`'s.
    pub fn into_call(self, mint: impl FnOnce() -> ApprovalOperationId) -> ApprovalDecideCall {
        ApprovalDecideCall {
            request_id: self.request_id,
            operation_id: self.operation_id.unwrap_or_else(mint),
            answer: self.answer,
        }
    }
}

/// `approval_pass_on`: passes the request up to the caller's own parent, or to people.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalPassOnArguments {
    pub caller_session_id: Option<SessionId>,
    pub request_id: ApprovalRequestId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<ApprovalOperationId>,
}

impl ApprovalPassOnArguments {
    /// The call with its operation id: the caller's own, or `mint`'s.
    pub fn into_call(self, mint: impl FnOnce() -> ApprovalOperationId) -> ApprovalPassOnCall {
        ApprovalPassOnCall {
            request_id: self.request_id,
            operation_id: self.operation_id.unwrap_or_else(mint),
        }
    }
}

/// A decide write as it leaves the application: its operation id is fixed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalDecideCall {
    pub request_id: ApprovalRequestId,
    pub operation_id: ApprovalOperationId,
    pub answer: ProviderAnswer,
}

impl ApprovalDecideCall {
    /// Central's wire request. The narrower parent answer widens to the wire `Answer`.
    #[must_use]
    pub fn into_wire(self) -> DecideApprovalAsSessionRequest {
        DecideApprovalAsSessionRequest {
            request_id: self.request_id,
            operation_id: self.operation_id,
            value: self.answer.into(),
        }
    }
}

/// A pass-on write as it leaves the application: its operation id is fixed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalPassOnCall {
    pub request_id: ApprovalRequestId,
    pub operation_id: ApprovalOperationId,
}

impl ApprovalPassOnCall {
    #[must_use]
    pub fn into_wire(self) -> PassOnApprovalRequest {
        PassOnApprovalRequest {
            request_id: self.request_id,
            operation_id: self.operation_id,
        }
    }
}
