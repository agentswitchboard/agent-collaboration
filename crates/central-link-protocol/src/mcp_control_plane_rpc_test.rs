use super::{
    ApprovalListFilter, MCP_TOOL_ARGUMENTS_PART_MAX_BYTES, McpPersonOp, McpPersonRefusal,
    McpPersonReply, McpPortalOp, McpPortalRefusal, McpPortalReply, McpToolApprovalDecision,
    McpToolArguments,
};
use serde_json::json;

const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000000a";
const OPERATION: &str = "019f0000-0000-7000-8000-00000000000b";
const KEY: &str = "019f0000-0000-7000-8000-00000000000c";

fn evaluate() -> serde_json::Value {
    json!({
        "operation": "evaluateAndStart",
        "callerToken": "header.payload.signature",
        "workspaceId": WORKSPACE,
        "exposedToolName": "linear__create_issue",
        "arguments": {"title": "Bug"},
        "operationKey": KEY,
    })
}

/// M2: each portal call carries exactly its own credential. An
/// EvaluateAndStart presenting a poll token, or a poll presenting a JWT, is
/// refused at decode, before any Central logic runs.
#[test]
fn a_portal_call_refuses_a_credential_of_another_kind() {
    let decoded: McpPortalOp = serde_json::from_value(evaluate()).unwrap();
    assert!(matches!(decoded, McpPortalOp::EvaluateAndStart { .. }));
    let mut with_poll_token = evaluate();
    with_poll_token["centralPollToken"] = json!("token");
    assert!(serde_json::from_value::<McpPortalOp>(with_poll_token).is_err());
    let poll_with_jwt = json!({
        "operation": "pollDecision",
        "operationId": OPERATION,
        "centralPollToken": "token",
        "callerToken": "header.payload.signature",
    });
    assert!(serde_json::from_value::<McpPortalOp>(poll_with_jwt).is_err());
    let mut stock = evaluate();
    stock["operationKey"] = serde_json::Value::Null;
    assert!(matches!(
        serde_json::from_value::<McpPortalOp>(stock).unwrap(),
        McpPortalOp::EvaluateAndStart {
            operation_key: None,
            ..
        }
    ));
    let mut uuid_v4_key = evaluate();
    uuid_v4_key["operationKey"] = json!("8f0c1c9e-8b8c-4d2a-9f3e-1a2b3c4d5e6f");
    assert!(serde_json::from_value::<McpPortalOp>(uuid_v4_key).is_err());
}

#[test]
fn replies_and_refusals_round_trip_with_their_closed_tags() {
    let refused = McpPortalReply::Refused {
        reason: McpPortalRefusal::OperationConflict,
    };
    let text = serde_json::to_value(&refused).unwrap();
    assert_eq!(
        text,
        json!({"result": "refused", "reason": {"kind": "operationConflict"}})
    );
    assert_eq!(
        serde_json::from_value::<McpPortalReply>(text).unwrap(),
        refused
    );
    assert!(
        serde_json::from_value::<McpPortalReply>(
            json!({"result": "refused", "reason": {"kind": "approvedByAgent"}})
        )
        .is_err()
    );
}

/// D7 / D11: a tool approval decision is a person's call with a closed
/// decision; there is no auto-decide or pass-on spelling.
#[test]
fn a_person_decides_with_a_closed_decision_only() {
    let decide = json!({
        "operation": "decideMcpToolApproval",
        "operationId": OPERATION,
        "approvalId": KEY,
        "decision": "approve",
    });
    assert!(matches!(
        serde_json::from_value::<McpPersonOp>(decide.clone()).unwrap(),
        McpPersonOp::DecideMcpToolApproval {
            decision: McpToolApprovalDecision::Approve,
            ..
        }
    ));
    for refused in ["autoDecide", "passOn", "Approve"] {
        let mut changed = decide.clone();
        changed["decision"] = json!(refused);
        assert!(serde_json::from_value::<McpPersonOp>(changed).is_err());
    }
    assert!(
        serde_json::from_value::<McpPersonOp>(
            json!({"operation": "passOnMcpToolApproval", "approvalId": KEY})
        )
        .is_err()
    );
}

#[test]
fn read_mcp_tool_arguments_is_a_closed_read_with_part_expired_and_invalid_position() {
    assert_eq!(MCP_TOOL_ARGUMENTS_PART_MAX_BYTES, 128 * 1024);
    let read_json = json!({
        "operation": "readMcpToolArguments",
        "approvalId": KEY,
        "fromByte": 0,
    });
    let op: McpPersonOp = serde_json::from_value(read_json.clone()).unwrap();
    assert!(!op.mutates());
    assert!(op.operation_id().is_none());
    assert_eq!(serde_json::to_value(&op).unwrap(), read_json);

    let mut with_extra = read_json.clone();
    with_extra["extra"] = json!(true);
    assert!(serde_json::from_value::<McpPersonOp>(with_extra).is_err());

    let mut negative_offset = read_json.clone();
    negative_offset["fromByte"] = json!(-1);
    assert!(serde_json::from_value::<McpPersonOp>(negative_offset).is_err());

    let mut string_offset = read_json.clone();
    string_offset["fromByte"] = json!("0");
    assert!(serde_json::from_value::<McpPersonOp>(string_offset).is_err());

    let mut uuid_v4 = read_json;
    uuid_v4["approvalId"] = json!("8f0c1c9e-8b8c-4d2a-9f3e-1a2b3c4d5e6f");
    assert!(serde_json::from_value::<McpPersonOp>(uuid_v4).is_err());

    let single = McpPersonReply::ToolArguments {
        arguments: McpToolArguments::Part {
            text: "{\"title\":\"Bug\"}".to_owned(),
            from_byte: 0,
            next_byte: None,
            total_bytes: 15,
        },
    };
    let single_json = serde_json::to_value(&single).unwrap();
    assert_eq!(
        single_json,
        json!({
            "result": "toolArguments",
            "arguments": {
                "kind": "part",
                "text": "{\"title\":\"Bug\"}",
                "fromByte": 0,
                "nextByte": null,
                "totalBytes": 15,
            }
        })
    );
    assert_eq!(
        serde_json::from_value::<McpPersonReply>(single_json).unwrap(),
        single
    );

    let expired = McpPersonReply::ToolArguments {
        arguments: McpToolArguments::Expired {},
    };
    let expired_json = serde_json::to_value(&expired).unwrap();
    assert_eq!(
        expired_json,
        json!({"result": "toolArguments", "arguments": {"kind": "expired"}})
    );
    assert_eq!(
        serde_json::from_value::<McpPersonReply>(expired_json).unwrap(),
        expired
    );
    assert!(
        serde_json::from_value::<McpPersonReply>(json!({
            "result": "toolArguments",
            "arguments": {"kind": "expired", "extra": 1}
        }))
        .is_err()
    );

    let invalid = McpPersonReply::Refused {
        reason: McpPersonRefusal::InvalidPosition,
    };
    let invalid_json = serde_json::to_value(&invalid).unwrap();
    assert_eq!(
        invalid_json,
        json!({"result": "refused", "reason": {"kind": "invalidPosition"}})
    );
    assert_eq!(
        serde_json::from_value::<McpPersonReply>(invalid_json).unwrap(),
        invalid
    );
}

#[test]
fn list_mcp_tool_approvals_requires_filter_and_uses_cursor_not_after() {
    for (filter_str, expected_filter) in [
        ("waiting", ApprovalListFilter::Waiting),
        ("all", ApprovalListFilter::All),
    ] {
        let list_json = json!({
            "operation": "listMcpToolApprovals",
            "workspaceId": WORKSPACE,
            "filter": filter_str,
            "cursor": KEY,
            "limit": 25,
        });
        let op: McpPersonOp = serde_json::from_value(list_json.clone()).unwrap();
        assert!(!op.mutates());
        assert!(op.operation_id().is_none());
        assert!(matches!(
            op,
            McpPersonOp::ListMcpToolApprovals { filter, limit: 25, .. } if filter == expected_filter
        ));
        assert_eq!(serde_json::to_value(&op).unwrap(), list_json);
    }

    // Missing required `filter` is refused.
    assert!(
        serde_json::from_value::<McpPersonOp>(json!({
            "operation": "listMcpToolApprovals",
            "workspaceId": null,
            "cursor": null,
            "limit": 50,
        }))
        .is_err()
    );
    // Retired `after` field is refused.
    assert!(
        serde_json::from_value::<McpPersonOp>(json!({
            "operation": "listMcpToolApprovals",
            "workspaceId": null,
            "filter": "waiting",
            "after": KEY,
            "limit": 50,
        }))
        .is_err()
    );
    // Unknown filter value is refused.
    assert!(
        serde_json::from_value::<McpPersonOp>(json!({
            "operation": "listMcpToolApprovals",
            "workspaceId": null,
            "filter": "pending",
            "cursor": null,
            "limit": 50,
        }))
        .is_err()
    );
}
