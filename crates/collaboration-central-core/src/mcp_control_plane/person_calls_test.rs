//! The `/ws/web` wire operations on real SQLite: F-35 holds through
//! `execute_person_op` even for an Org Manager whose link carries the org
//! settings permission, and a write's answer is the plane's own.
use super::CatalogAuthority;
use super::governance_test::{approval_id, personal_world};
use super::test_fixtures::{ALICE, QUINN, at, person};
use central_link_protocol::mcp_control_plane_rpc::{
    McpPersonOp, McpPersonRefusal, McpPersonReply, McpToolApprovalDecision,
};
use serde_json::json;

const ORG_MANAGER: CatalogAuthority = CatalogAuthority {
    manages_organization: true,
};
const OPERATION: &str = "019f0000-0000-7000-8000-0000000d0001";

#[tokio::test]
async fn the_wire_operations_keep_a_personal_approval_to_its_owner() {
    let (world, _) = personal_world().await;
    let plane = world.plane();
    let started = plane
        .evaluate_and_start(
            &world.session_caller(),
            "personal_gmail__create_issue",
            json!({"to": "x"}),
            None,
            at(10),
        )
        .await
        .unwrap();
    let approval = approval_id(&started.reply);
    let run = |who: &str, operation: McpPersonOp| {
        let plane = world.plane();
        let who = person(who);
        async move {
            plane
                .execute_person_op(&who, ORG_MANAGER, operation, at(11))
                .await
                .unwrap()
        }
    };
    let list = || McpPersonOp::ListMcpToolApprovals {
        workspace_id: None,
        after: None,
        limit: 50,
    };
    let decide = || McpPersonOp::DecideMcpToolApproval {
        operation_id: OPERATION.parse().unwrap(),
        approval_id: approval.clone(),
        decision: McpToolApprovalDecision::Approve,
    };
    let McpPersonReply::Approvals { approvals, .. } = run(QUINN, list()).await else {
        panic!()
    };
    assert!(approvals.is_empty(), "Manager Q lists nothing of Alice's");
    assert_eq!(
        run(
            QUINN,
            McpPersonOp::ReadMcpToolApproval {
                approval_id: approval.clone()
            }
        )
        .await,
        McpPersonReply::Refused {
            reason: McpPersonRefusal::NotPermitted
        }
    );
    assert_eq!(
        run(QUINN, decide()).await,
        McpPersonReply::Refused {
            reason: McpPersonRefusal::NotPermitted
        }
    );
    let McpPersonReply::Approvals { approvals, .. } = run(ALICE, list()).await else {
        panic!()
    };
    assert_eq!(approvals.len(), 1);
    assert!(matches!(
        run(ALICE, decide()).await,
        McpPersonReply::Approval { .. }
    ));
    assert_eq!(
        world
            .store
            .count("SELECT count(*) FROM durable_action_approvals WHERE state='approved'")
            .await,
        1
    );
}
