//! Person Link specimens for `mcpPerson`: approval list/read/decide,
//! `readMcpToolArguments` (`part` one and several, `expired`, `invalidPosition`),
//! and `updateConnectorTools` (enum-variant `i64` and `unknown` `inputSchema`).

use super::{APPROVAL, CORRELATION, OPERATION, ORGANIZATION, PERSON, WORKSPACE, round_trip};
use crate::FrameDirection;
use serde_json::{Value, json};
use specta::datatype::{DataType, Fields, NamedDataType, Primitive};
use std::fmt::Write as _;

pub(super) fn rewrite_mcp_i64_fields(definition: &mut NamedDataType, number: &DataType) {
    match &mut definition.ty {
        Some(DataType::Struct(record)) => {
            let Fields::Named(fields) = &mut record.fields else {
                return;
            };
            for (name, field) in &mut fields.fields {
                match (definition.name.as_ref(), name.as_ref(), &mut field.ty) {
                    ("ConnectorView", "tool_schema_revision" | "catalog_revision", Some(ty))
                    | ("AccountView", "account_generation", Some(ty))
                    | (
                        "AttachmentView",
                        "attachment_revision" | "workspace_policy_revision",
                        Some(ty),
                    )
                    | ("ToolRuleView", "reviewed_tool_schema_revision", Some(ty))
                    | (
                        "PolicyProposalView",
                        "expected_policy_revision"
                        | "expected_catalog_revision"
                        | "expected_attachment_revision",
                        Some(ty),
                    )
                    | (
                        "PreparedCeremony",
                        "expected_prior_generation" | "target_generation",
                        Some(ty),
                    ) if *ty == DataType::Primitive(Primitive::i64) => {
                        *ty = number.clone();
                    }
                    _ => {}
                }
            }
        }
        Some(DataType::Enum(variants)) => {
            for (variant_name, variant) in &mut variants.variants {
                let Fields::Named(fields) = &mut variant.fields else {
                    continue;
                };
                for (name, field) in &mut fields.fields {
                    if definition.name.as_ref() == "McpPersonOp"
                        && variant_name.as_ref() == "UpdateConnectorTools"
                        && name.as_ref() == "expected_catalog_revision"
                        && field.ty.as_ref() == Some(&DataType::Primitive(Primitive::i64))
                    {
                        field.ty = Some(number.clone());
                    }
                }
            }
        }
        _ => {}
    }
}

const ATTACHMENT: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f4";
const CONNECTOR: &str = "01890f2e-7b4c-7cc0-98c4-0000000000f6";
const CREATED_AT: &str = "2026-12-06T10:00:00Z";
const EXPIRES_AT: &str = "2026-12-06T11:00:00Z";
const DIGEST: &str = "0000000000000000000000000000000000000000000000000000000000000000";

fn approval_card(approved: bool) -> Value {
    json!({
        "approvalId": APPROVAL,
        "operationId": OPERATION,
        "workspaceId": WORKSPACE,
        "caller": {"kind": "personOauth", "personId": PERSON},
        "attachmentId": ATTACHMENT,
        "alias": "docs",
        "toolName": "write",
        "accountId": null,
        "intentDigest": DIGEST,
        "requiredApproverPersonId": null,
        "state": if approved { "approved" } else { "pending" },
        "resolutionReason": if approved { json!("managerApproved") } else { Value::Null },
        "decidedByPersonId": if approved { json!(PERSON) } else { Value::Null },
        "decidedAt": if approved { json!(CREATED_AT) } else { Value::Null },
        "consumedAt": null,
        "expiresAt": EXPIRES_AT,
        "createdAt": CREATED_AT,
    })
}

pub(super) fn mcp_person() -> (&'static str, Value, Value) {
    (
        "mcpPerson",
        json!({
            "operation": "readMcpToolArguments",
            "approvalId": APPROVAL,
            "fromByte": 0,
        }),
        json!({
            "result": "toolArguments",
            "arguments": {
                "kind": "part",
                "text": "{\"title\":\"Bug\"}",
                "fromByte": 0,
                "nextByte": null,
                "totalBytes": 15,
            }
        }),
    )
}

fn push_exchange(assignments: &mut String, request: Value, reply: Value) {
    let request_frame = round_trip(
        &json!({"kind":"callCentral","correlationId":CORRELATION,
                "request":{"call":"mcpPerson","envelope":{"target":ORGANIZATION,"body":request}}}),
        FrameDirection::ToCentral,
    );
    let reply_frame = round_trip(
        &json!({"kind":"centralCallReply","correlationId":CORRELATION,
                "result":{"kind":"answered","reply":{"call":"mcpPerson",
                "envelope":{"target":ORGANIZATION,"body":reply}}}}),
        FrameDirection::ToRouter,
    );
    writeln!(
        assignments,
        "({request_frame} satisfies Wire.PersonLinkCallEnvelope_Deserialize);"
    )
    .unwrap();
    writeln!(
        assignments,
        "({reply_frame} satisfies Wire.PersonLinkReplyEnvelope_Serialize);"
    )
    .unwrap();
}

pub(super) fn append_mcp_person_variants(assignments: &mut String) {
    // List (waiting + all with cursor), read, decide approval cards.
    push_exchange(
        assignments,
        json!({"operation":"listMcpToolApprovals","workspaceId":WORKSPACE,"filter":"waiting","cursor":null,"limit":50}),
        json!({"result":"approvals","approvals":[approval_card(false)],"next":null}),
    );
    push_exchange(
        assignments,
        json!({"operation":"listMcpToolApprovals","workspaceId":null,"filter":"all","cursor":APPROVAL,"limit":20}),
        json!({"result":"approvals","approvals":[approval_card(true)],"next":APPROVAL}),
    );
    push_exchange(
        assignments,
        json!({"operation":"readMcpToolApproval","approvalId":APPROVAL}),
        json!({"result":"approval","approval":approval_card(false)}),
    );
    push_exchange(
        assignments,
        json!({"operation":"decideMcpToolApproval","operationId":OPERATION,"approvalId":APPROVAL,"decision":"approve"}),
        json!({"result":"approval","approval":approval_card(true)}),
    );
    // Multi-part arguments read (part 1 -> part 2), expired, and invalidPosition.
    push_exchange(
        assignments,
        json!({"operation":"readMcpToolArguments","approvalId":APPROVAL,"fromByte":0}),
        json!({"result":"toolArguments","arguments":{
            "kind":"part","text":"{\"a\":1,","fromByte":0,"nextByte":7,"totalBytes":13
        }}),
    );
    push_exchange(
        assignments,
        json!({"operation":"readMcpToolArguments","approvalId":APPROVAL,"fromByte":7}),
        json!({"result":"toolArguments","arguments":{
            "kind":"part","text":"\"b\":2}","fromByte":7,"nextByte":null,"totalBytes":13
        }}),
    );
    push_exchange(
        assignments,
        json!({"operation":"readMcpToolArguments","approvalId":APPROVAL,"fromByte":0}),
        json!({"result":"toolArguments","arguments":{"kind":"expired"}}),
    );
    push_exchange(
        assignments,
        json!({"operation":"readMcpToolArguments","approvalId":APPROVAL,"fromByte":13}),
        json!({"result":"refused","reason":{"kind":"invalidPosition"}}),
    );
    // Enum-variant i64 (`expectedCatalogRevision`) and unknown JSON (`inputSchema`).
    push_exchange(
        assignments,
        json!({
            "operation": "updateConnectorTools",
            "operationId": OPERATION,
            "connectorId": CONNECTOR,
            "expectedCatalogRevision": 1,
            "tools": [{
                "toolName": "write",
                "schemaRevision": 1,
                "inputSchema": {"type": "object", "properties": {"title": {"type": "string"}}},
                "requiredScopes": [],
            }]
        }),
        json!({
            "result": "connector",
            "connector": {
                "connectorId": CONNECTOR,
                "scope": {"kind": "org"},
                "displayName": "Docs",
                "endpointUrl": "https://docs.example/mcp",
                "backendKind": "remoteMcp",
                "authMode": "noAuth",
                "defaults": {"defaultMode": "ask", "perTool": {}},
                "orgHardCeiling": null,
                "tools": [{
                    "toolName": "write",
                    "schemaRevision": 1,
                    "inputSchema": {"type": "object", "properties": {"title": {"type": "string"}}},
                    "requiredScopes": [],
                }],
                "toolSchemaRevision": 1,
                "catalogRevision": 2,
                "state": "registered",
            }
        }),
    );
}
