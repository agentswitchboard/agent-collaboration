use super::{McpPersonOp, McpPortalOp, McpPortalRefusal, McpPortalReply, McpToolApprovalDecision};
use serde_json::json;

const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000000a";
const OPERATION: &str = "019f0000-0000-7000-8000-00000000000b";
const KEY: &str = "019f0000-0000-7000-8000-00000000000c";

#[test]
fn armed_dispatch_refuses_legacy_and_noncanonical_intent_digests() {
    let mut dispatch = json!({
        "orgId": KEY, "workspaceId": WORKSPACE, "operationId": OPERATION,
        "dispatchLeaseId": KEY, "armedDeadline":"2026-12-10T10:00:00Z",
        "attachmentId": KEY, "accountId": null, "accountGeneration": 0,
        "connectorUrl":"https://mcp.example/mcp", "toolName":"create_issue",
        "canonicalArguments": {}, "backendKind":"remoteMcp",
        "intentDigest":"a".repeat(128), "allowedHosts":[]
    });
    let accepted: super::ArmedDispatch = serde_json::from_value(dispatch.clone()).unwrap();
    assert_eq!(serde_json::to_value(accepted).unwrap(), dispatch);
    for invalid in [
        "a".repeat(64),
        "F".repeat(128),
        "g".repeat(128),
        "0".repeat(129),
    ] {
        dispatch["intentDigest"] = json!(invalid);
        assert!(serde_json::from_value::<super::ArmedDispatch>(dispatch.clone()).is_err());
    }
}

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
