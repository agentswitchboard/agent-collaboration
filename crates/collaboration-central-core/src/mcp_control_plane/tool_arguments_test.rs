//! SQLite proofs for `ReadMcpToolArguments`:
//! - Authority, F-35, workspace isolation, unknown approval, check-order oracle
//!   guard, wrong positions, NULL -> `expired`, corrupt empty/missing rows, and
//!   mid-read revocation between two parts.
//! - Retained pre-change `DecideMcpToolApproval` answers replay unchanged, and
//!   reading arguments works before and after a decision without writing state.
use super::CatalogAuthority;
use super::call_fixtures::{org_world, pending};
use super::governance_test::{approval_id, personal_world};
use super::test_fixtures::{ALICE, BOB, QUINN, at, person};
use crate::organization_request_replay::digest;
use central_link_protocol::mcp_control_plane_rpc::{
    MCP_TOOL_ARGUMENTS_PART_MAX_BYTES, McpPersonOp, McpPersonRefusal, McpPersonReply,
    McpToolApprovalDecision, McpToolArguments,
};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use fleet_workspace_access::ActorIdentityPlan;
use serde_json::json;
use workspace_model::mcp_control_plane::McpToolApprovalId;

/// Approval id absent from any seeded store.
const UNKNOWN_APPROVAL: &str = "019f0000-0000-7000-8000-00000000ffff";
/// Workspace Member (no `ApproveToolCalls`) in W.
const CARA: &str = "019f0000-0000-7000-8000-0000000ca7a0";
/// Request id for pre-change retained-decision replay proof.
const RETAINED_DECIDE_OP: &str = "019f0000-0000-7000-8000-0000000d9001";
/// Request-log actor id for Alice in the retained-decision replay proof.
const ALICE_ACTOR: &str = "019f0000-0000-7000-8000-0000000ac702";
const ORG_MANAGER: CatalogAuthority = CatalogAuthority {
    manages_organization: true,
};

#[tokio::test]
async fn authority_workspace_isolation_oracle_order_and_corruption_hold() {
    let world = org_world().await;
    world.store.seed("
INSERT INTO signin_person_authorization_floors(id,organization_id,person_id,minimum_revision,state,created_at,updated_at) VALUES
 ('019f0000-0000-7000-8000-000000000f04','019f0000-0000-7000-8000-000000000001','019f0000-0000-7000-8000-0000000ca7a0',7,'active',0,0);
INSERT INTO workspace_members(membership_id,workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id,removed_at,removed_by_person_id,created_at,updated_at) VALUES
 ('019f0000-0000-7000-8000-000000000e05','019f0000-0000-7000-8000-00000000000a','019f0000-0000-7000-8000-0000000ca7a0','workspace_member','active',1,'invite','019f0000-0000-7000-8000-00000000b0b0',NULL,NULL,'2026-12-10T10:00:00.000Z','2026-12-10T10:00:00.000Z');
").await;
    let call = pending(
        &world
            .plane()
            .evaluate_and_start(
                &world.session_caller(),
                "linear__create_issue",
                json!({"quote": "a\"b", "emoji": "🚀", "big": 9_007_199_254_740_993_i64}),
                None,
                at(1),
            )
            .await
            .unwrap()
            .reply,
    );
    let stored = world
        .store
        .text(&format!(
            "SELECT canonical_invocation_json FROM mcp_operations WHERE operation_id='{}'",
            call.operation
        ))
        .await;
    let total = u32::try_from(stored.len()).unwrap();
    let emoji_offset = u32::try_from(stored.find('🚀').unwrap()).unwrap();
    let plane = world.plane();

    // Unknown approval -> NotFound (even with invalid position).
    let unknown: McpToolApprovalId = UNKNOWN_APPROVAL.parse().unwrap();
    assert_eq!(
        plane
            .read_tool_approval_arguments(&person(ALICE), &unknown, u32::MAX)
            .await
            .unwrap(),
        McpPersonReply::Refused {
            reason: McpPersonRefusal::NotFound
        }
    );

    // Another person (Cara: member without ApproveToolCalls) and another
    // workspace (Bob: manager of W2 only) get NotPermitted even for bogus
    // positions or mid-character offsets (no text/length/boundary oracle).
    for unauthorized in [CARA, BOB] {
        for offset in [0, total, total + 10, emoji_offset + 1] {
            assert_eq!(
                plane
                    .read_tool_approval_arguments(&person(unauthorized), &call.approval, offset)
                    .await
                    .unwrap(),
                McpPersonReply::Refused {
                    reason: McpPersonRefusal::NotPermitted
                },
                "{unauthorized} offset {offset}"
            );
        }
    }

    // Authorized Alice reads the exact stored string and writes nothing.
    let audit_before = world
        .store
        .count("SELECT count(*) FROM mcp_operation_audit_log")
        .await;
    let log_before = world
        .store
        .count("SELECT count(*) FROM runtime_request_log")
        .await;
    assert_eq!(
        plane
            .execute_person_op(
                &person(ALICE),
                ORG_MANAGER,
                McpPersonOp::ReadMcpToolArguments {
                    approval_id: call.approval.clone(),
                    from_byte: 0,
                },
                at(2),
            )
            .await
            .unwrap(),
        McpPersonReply::ToolArguments {
            arguments: McpToolArguments::Part {
                text: stored.clone(),
                from_byte: 0,
                next_byte: None,
                total_bytes: total,
            }
        }
    );
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM mcp_operation_audit_log")
            .await,
        audit_before
    );
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM runtime_request_log")
            .await,
        log_before
    );

    // NULL canonical_invocation_json -> expired (checked before position),
    // while unauthorized callers STILL get NotPermitted first.
    world
        .store
        .seed(&format!(
            "UPDATE mcp_operations SET canonical_invocation_json=NULL WHERE operation_id='{}'",
            call.operation
        ))
        .await;
    assert_eq!(
        plane
            .read_tool_approval_arguments(&person(BOB), &call.approval, 0)
            .await
            .unwrap(),
        McpPersonReply::Refused {
            reason: McpPersonRefusal::NotPermitted
        }
    );
    for offset in [0, total + 50] {
        assert_eq!(
            plane
                .read_tool_approval_arguments(&person(ALICE), &call.approval, offset)
                .await
                .unwrap(),
            McpPersonReply::ToolArguments {
                arguments: McpToolArguments::Expired {}
            },
            "expired offset {offset}"
        );
    }

    // Corrupt empty string -> StoreFailure::Corrupt (and unauthorized still gets NotPermitted).
    world
        .store
        .seed(&format!(
            "UPDATE mcp_operations SET canonical_invocation_json='' WHERE operation_id='{}'",
            call.operation
        ))
        .await;
    assert_eq!(
        plane
            .read_tool_approval_arguments(&person(BOB), &call.approval, 0)
            .await
            .unwrap(),
        McpPersonReply::Refused {
            reason: McpPersonRefusal::NotPermitted
        }
    );
    assert_eq!(
        plane
            .read_tool_approval_arguments(&person(ALICE), &call.approval, 0)
            .await,
        Err(corrupt("mcp_operations.canonical_invocation_json"))
    );

    // Missing mcp_operations row -> StoreFailure::Corrupt (while unauthorized still gets NotPermitted).
    world
        .store
        .seed(&format!(
            "PRAGMA foreign_keys=OFF; DELETE FROM mcp_operations WHERE operation_id='{}'; PRAGMA foreign_keys=ON;",
            call.operation
        ))
        .await;
    assert_eq!(
        plane
            .read_tool_approval_arguments(&person(BOB), &call.approval, 0)
            .await
            .unwrap(),
        McpPersonReply::Refused {
            reason: McpPersonRefusal::NotPermitted
        }
    );
    assert_eq!(
        plane
            .read_tool_approval_arguments(&person(ALICE), &call.approval, 0)
            .await,
        Err(corrupt("mcp_tool_approval_details.operation_id"))
    );
}

#[tokio::test]
async fn personal_approval_arguments_stay_pinned_to_owner_under_f35() {
    let (world, _) = personal_world().await;
    let started = world
        .plane()
        .evaluate_and_start(
            &world.session_caller(),
            "personal_gmail__create_issue",
            json!({"to": "owner@example.com", "body": "secret"}),
            None,
            at(10),
        )
        .await
        .unwrap();
    let approval = approval_id(&started.reply);
    assert_eq!(
        world
            .plane()
            .read_tool_approval_arguments(&person(QUINN), &approval, 0)
            .await
            .unwrap(),
        McpPersonReply::Refused {
            reason: McpPersonRefusal::NotPermitted
        },
        "Manager Quinn must never read Alice's personal-account arguments"
    );
    let reply = world
        .plane()
        .read_tool_approval_arguments(&person(ALICE), &approval, 0)
        .await
        .unwrap();
    assert!(matches!(
        reply,
        McpPersonReply::ToolArguments {
            arguments: McpToolArguments::Part {
                next_byte: None,
                ..
            }
        }
    ));
}

#[tokio::test]
async fn losing_right_between_two_parts_refuses_the_second_part() {
    for revocation in [
        "UPDATE workspace_members SET role='workspace_member' WHERE person_id='019f0000-0000-7000-8000-0000000a11ce'",
        "UPDATE workspace_members SET state='removed',removed_at='2026-12-10T10:00:01.000Z',removed_by_person_id='019f0000-0000-7000-8000-00000000b0b0' WHERE person_id='019f0000-0000-7000-8000-0000000a11ce'",
    ] {
        let world = org_world().await;
        let big = "x".repeat(MCP_TOOL_ARGUMENTS_PART_MAX_BYTES + 2048);
        let call = pending(
            &world
                .plane()
                .evaluate_and_start(
                    &world.session_caller(),
                    "linear__create_issue",
                    json!({"payload": big}),
                    None,
                    at(1),
                )
                .await
                .unwrap()
                .reply,
        );
        let first = world
            .plane()
            .read_tool_approval_arguments(&person(ALICE), &call.approval, 0)
            .await
            .unwrap();
        let McpPersonReply::ToolArguments {
            arguments:
                McpToolArguments::Part {
                    next_byte: Some(next),
                    ..
                },
        } = first
        else {
            panic!("expected multi-part first reply, got {first:?}");
        };
        world.store.seed(revocation).await;
        assert_eq!(
            world
                .plane()
                .read_tool_approval_arguments(&person(ALICE), &call.approval, next)
                .await
                .unwrap(),
            McpPersonReply::Refused {
                reason: McpPersonRefusal::NotPermitted
            },
            "{revocation}"
        );
    }
}

#[tokio::test]
async fn a_decision_kept_before_this_change_replays_unchanged_and_arguments_stay_readable() {
    let world = org_world().await;
    let call = pending(
        &world
            .plane()
            .evaluate_and_start(
                &world.session_caller(),
                "linear__create_issue",
                json!({"title": "Before T-0140", "count": 42}),
                None,
                at(1),
            )
            .await
            .unwrap()
            .reply,
    );
    let stored = world
        .store
        .text(&format!(
            "SELECT canonical_invocation_json FROM mcp_operations WHERE operation_id='{}'",
            call.operation
        ))
        .await;
    let McpPersonReply::Approval { approval: card } = world
        .plane()
        .decide_tool_approval(
            &person(ALICE),
            &call.approval,
            McpToolApprovalDecision::Approve,
            at(3),
        )
        .await
        .unwrap()
    else {
        panic!("expected approved card");
    };
    // Exact pre-T-0140 wire JSON shape (no `arguments` field on the card)
    // retained in `runtime_request_log` before this change shipped.
    let pre_change_reply = json!({
        "result": "approval",
        "approval": {
            "approvalId": card.approval_id,
            "operationId": card.operation_id,
            "workspaceId": card.workspace_id,
            "caller": card.caller,
            "attachmentId": card.attachment_id,
            "alias": card.alias,
            "toolName": card.tool_name,
            "accountId": card.account_id,
            "intentDigest": card.intent_digest,
            "requiredApproverPersonId": card.required_approver_person_id,
            "state": "approved",
            "resolutionReason": "managerApproved",
            "decidedByPersonId": ALICE,
            "decidedAt": card.decided_at,
            "consumedAt": null,
            "expiresAt": card.expires_at,
            "createdAt": card.created_at,
        }
    });
    let decide_op = McpPersonOp::DecideMcpToolApproval {
        operation_id: RETAINED_DECIDE_OP.parse().unwrap(),
        approval_id: call.approval.clone(),
        decision: McpToolApprovalDecision::Approve,
    };
    let op_digest = digest(&decide_op).unwrap();
    let answer_sql = pre_change_reply.to_string().replace('\'', "''");
    world
        .store
        .seed(&format!(
            "INSERT INTO runtime_request_log (request_id,caller,content_digest,answer,created_at,updated_at) VALUES ('{RETAINED_DECIDE_OP}','{ALICE_ACTOR}','{op_digest}','{answer_sql}','2026-12-10T10:00:03+00:00','2026-12-10T10:00:03+00:00')"
        ))
        .await;

    let replayed = world
        .plane()
        .execute_person_write(
            &person(ALICE),
            ORG_MANAGER,
            decide_op,
            ActorIdentityPlan {
                actor: ALICE_ACTOR.parse().unwrap(),
                statements: Vec::new(),
            },
            at(5),
            None,
        )
        .await
        .unwrap();
    assert_eq!(serde_json::to_value(&replayed).unwrap(), pre_change_reply);

    // Arguments remain readable character for character after the decision.
    assert_eq!(
        world
            .plane()
            .read_tool_approval_arguments(&person(ALICE), &call.approval, 0)
            .await
            .unwrap(),
        McpPersonReply::ToolArguments {
            arguments: McpToolArguments::Part {
                text: stored.clone(),
                from_byte: 0,
                next_byte: None,
                total_bytes: u32::try_from(stored.len()).unwrap(),
            }
        }
    );
}
