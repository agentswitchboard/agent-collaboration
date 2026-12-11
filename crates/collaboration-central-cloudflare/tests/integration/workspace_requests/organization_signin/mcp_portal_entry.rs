//! DEL-MP-1a M2 on workerd: the MCP portal route on an organization's object
//! answers only a request the private link entry built, marked
//! `x-central-entry: private-mcp-portal`. A caller-supplied marker on the
//! public Worker reaches no object, and the held Stage 1 calls do nothing.
use super::support::{Fixture, ORG};
use central_link_protocol::mcp_control_plane_rpc::MCP_PORTAL_ROUTE;
use serde_json::json;

const UNKNOWN_OPERATION: &str = "019f0000-0000-7000-8000-00000000c7a1";

fn poll(organization: &str) -> serde_json::Value {
    json!({"organizationId": organization, "call": {"operation": "pollDecision",
        "operationId": UNKNOWN_OPERATION, "centralPollToken": "not-a-token"}})
}

async fn object_calls(client: &reqwest::Client, origin: &str, organization: &str) -> u64 {
    client
        .get(format!(
            "{origin}/test-support/front-door/object-calls/{organization}"
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn the_portal_route_answers_only_the_private_entry() {
    let f = Fixture::new().await;
    assert_eq!(f.provision().await.0, 200);
    f.floors().await;
    let client = crate::workspace_requests::support::http_client_builder()
        .no_proxy()
        .pool_max_idle_per_host(0)
        .build()
        .unwrap();
    let origin = f.host.public_origin().to_owned();

    // Built outside every entry: an empty 403, before any body is read.
    let unmarked = client
        .post(format!(
            "{origin}/test-support/front-door/unmarked/{ORG}{MCP_PORTAL_ROUTE}"
        ))
        .json(&poll(ORG))
        .send()
        .await
        .unwrap();
    assert_eq!(unmarked.status().as_u16(), 403);
    assert!(unmarked.bytes().await.unwrap().is_empty());

    // A caller-supplied marker on the public Worker reaches no object.
    let before = object_calls(&client, &origin, ORG).await;
    let forged = client
        .post(format!("{origin}{MCP_PORTAL_ROUTE}"))
        .header("x-central-entry", "private-mcp-portal")
        .json(&poll(ORG))
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status().as_u16(), 404);
    drop(forged);
    assert_eq!(object_calls(&client, &origin, ORG).await, before);

    // Through the private entry the object answers with a typed reply.
    let (status, reply) = f.post(MCP_PORTAL_ROUTE, &poll(ORG)).await;
    assert_eq!(status, 200);
    assert_eq!(
        reply,
        json!({"result": "refused", "reason": {"kind": "operationNotFound"}})
    );

    // A body that is not one portal call is refused whole.
    let (status, reply) = f
        .post(
            MCP_PORTAL_ROUTE,
            &json!({"organizationId": ORG, "call": {"operation": "evaluateAndStart",
                "centralPollToken": "a poll token is not a caller token"}}),
        )
        .await;
    assert_eq!((status, reply), (400, serde_json::Value::Null));

    // Stage 1 is not built: a caller-token call shows no proof and does nothing.
    let (status, reply) = f
        .post(
            MCP_PORTAL_ROUTE,
            &json!({"organizationId": ORG, "call": {"operation": "listTools",
                "callerToken": "unverifiable", "workspaceId": "019f0000-0000-7000-8000-00000000c7a2"}}),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(
        reply,
        json!({"result": "refused", "reason": {"kind": "unauthenticated"}})
    );
    f.close().await;
}
