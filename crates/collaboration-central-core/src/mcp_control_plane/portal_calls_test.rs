use super::*;
use crate::mcp_control_plane::test_fixtures::{QUINN, W, W2, World, at, workspace};

#[tokio::test]
async fn dispatch_refuses_missing_and_cross_workspace_proofs_for_both_caller_operations() {
    let world = World::new().await;
    let plane = world.plane();
    let elsewhere = world.person_caller(QUINN, W2);
    for operation in [
        McpPortalOp::ListTools {
            caller_token: String::new(),
            workspace_id: workspace(W),
        },
        McpPortalOp::EvaluateAndStart {
            caller_token: String::new(),
            workspace_id: workspace(W),
            exposed_tool_name: "docs__read".into(),
            arguments: serde_json::json!({}),
            operation_key: None,
        },
    ] {
        for proof in [None, Some(&elsewhere)] {
            assert_eq!(
                plane
                    .execute_portal_op(operation.clone(), proof, at(0))
                    .await
                    .unwrap(),
                McpPortalReply::Refused {
                    reason: McpPortalRefusal::Unauthenticated
                }
            );
        }
    }
}
