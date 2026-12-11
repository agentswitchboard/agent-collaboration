//! DEL-MP-1a M2 on the Tokio host: the MCP portal route is served only on the
//! owner-only private listener, with the same typed answers workerd gives,
//! and the held Stage 1 calls do nothing.
use super::support::{A, Fixture, Result, signed};
use central_link_protocol::mcp_control_plane_rpc::MCP_PORTAL_ROUTE;
use serde_json::json;

const UNKNOWN_OPERATION: &str = "019f0000-0000-7000-8000-00000000c7a1";

fn poll(organization: &str) -> serde_json::Value {
    json!({"organizationId": organization, "call": {"operation": "pollDecision",
        "operationId": UNKNOWN_OPERATION, "centralPollToken": "not-a-token"}})
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Route assertions state the portal contract while fixture errors propagate."
)]
#[tokio::test]
async fn the_private_listener_answers_portal_calls_like_workerd() -> Result {
    let f = Fixture::new().await?;
    assert_eq!(
        f.provision(A, &signed::stamp(A, signed::NOW_SECONDS)?)
            .await?
            .status,
        200
    );
    let polled = f.post(MCP_PORTAL_ROUTE, &poll(A)).await?;
    assert_eq!(polled.status, 200);
    assert_eq!(
        polled.value()?,
        json!({"result": "refused", "reason": {"kind": "operationNotFound"}})
    );
    // A poll token in place of a caller token is not one portal call.
    let mixed = f
        .post(
            MCP_PORTAL_ROUTE,
            &json!({"organizationId": A, "call": {"operation": "evaluateAndStart",
                "centralPollToken": "a poll token is not a caller token"}}),
        )
        .await?;
    assert_eq!((mixed.status, mixed.body.is_empty()), (400, true));
    // Stage 1 is not built: a caller-token call shows no proof and does nothing.
    let listed = f
        .post(
            MCP_PORTAL_ROUTE,
            &json!({"organizationId": A, "call": {"operation": "listTools",
                "callerToken": "unverifiable", "workspaceId": "019f0000-0000-7000-8000-00000000c7a2"}}),
        )
        .await?;
    assert_eq!(listed.status, 200);
    assert_eq!(
        listed.value()?,
        json!({"result": "refused", "reason": {"kind": "unauthenticated"}})
    );
    Ok(())
}
