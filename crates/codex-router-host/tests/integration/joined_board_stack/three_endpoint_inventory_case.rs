//! V14.4 (viii). All requests use the same served Unix socket, including the retired path.
use std::collections::BTreeSet;

use collaboration_client::central_tool_port::{ItemView, WorkspaceAnswer};
use collaboration_protocol::{ApiSocketPath, EndpointInventory, McpEndpoint};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};

use super::cli_parity_support::{post, rpc};
use super::stack_fixture::{AUTHOR, JoinedBoardStack, done};

const CASE: u8 = 0x29;

async fn listed(http: &Client, endpoint: McpEndpoint) -> BTreeSet<String> {
    let reply = rpc(http, endpoint, "tools/list", json!({})).await;
    assert!(
        reply
            .pointer("/result/nextCursor")
            .is_none_or(Value::is_null),
        "incomplete inventory"
    );
    reply
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(|tool| tool.get("name").and_then(Value::as_str).unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn session_and_central_workspace_inventories_share_one_listener_with_isolated_coordination() {
    let stack = JoinedBoardStack::start(CASE).await;
    let socket = stack
        .api
        .directory()
        .join(ApiSocketPath::ServiceSocket.file_name());
    let http = Client::builder()
        .unix_socket(socket)
        .no_proxy()
        .build()
        .unwrap();
    let workspace_args = json!({
        "callerSessionId": AUTHOR, "includeArchived": false,
        "cursor": {"order":"oldestFirst","position":null}, "limit":20
    });

    let session = listed(&http, McpEndpoint::Session).await;
    let workspace = listed(&http, McpEndpoint::Workspace).await;
    let coordination = listed(&http, McpEndpoint::Coordination).await;
    assert!(session.contains("endpoints_list"));
    assert!(workspace.contains("workspace_list"));
    assert!(coordination.contains("message_send"));
    assert!(coordination.contains("message_inbox"));
    assert!(session.is_disjoint(&workspace));
    assert!(session.is_disjoint(&coordination));
    assert!(workspace.is_disjoint(&coordination));

    let inventory = stack.client.list_endpoints().await.unwrap();
    assert_eq!(
        inventory.service_epoch,
        stack.client.identity().service_epoch
    );
    let raw = rpc(
        &http,
        McpEndpoint::Session,
        "tools/call",
        json!({"name":"endpoints_list","arguments":{}}),
    )
    .await;
    assert_eq!(raw["result"]["isError"], false);
    let served: EndpointInventory =
        serde_json::from_value(raw["result"]["structuredContent"].clone()).unwrap();
    assert_eq!(served.service_epoch, inventory.service_epoch);
    assert_eq!(served.sequence, inventory.sequence);
    assert_eq!(
        serde_json::to_value(served.endpoints).unwrap(),
        serde_json::to_value(inventory.endpoints).unwrap()
    );

    let page = stack
        .client
        .workspace_list(serde_json::from_value(workspace_args.clone()).unwrap())
        .await
        .unwrap();
    let WorkspaceAnswer::Page { items, .. } = done(&page) else {
        panic!("expected Central's workspace page");
    };
    let [ItemView::Workspace(item)] = items.as_slice() else {
        panic!("expected only the seeded workspace");
    };
    assert_eq!(item.workspace_id, stack.workspace);
    assert!(
        page.text.contains("Workspace: Release board"),
        "{}",
        page.text
    );

    for (name, arguments) in [
        ("workspace_list", workspace_args),
        ("endpoints_list", json!({})),
    ] {
        let refused = rpc(
            &http,
            McpEndpoint::Coordination,
            "tools/call",
            json!({"name":name,"arguments":arguments}),
        )
        .await;
        assert_eq!(refused["error"]["code"], -32602, "{name}: {refused}");
        assert_eq!(refused["error"]["message"], "tool not found");
        assert!(refused.get("result").is_none());
    }
    for name in [
        "area_create",
        "project_create",
        "project_list",
        "deliverable_create",
        "issue_create",
        "role_project_grant",
        "dependency_add",
        "backlog_add",
        "reference_add",
        "reference_link_add",
    ] {
        assert!(workspace.contains(name), "{name}");
        for endpoint in [McpEndpoint::Session, McpEndpoint::Coordination] {
            let reply = rpc(
                &http,
                endpoint,
                "tools/call",
                json!({"name":name,"arguments":{}}),
            )
            .await;
            assert_eq!(
                reply["error"]["code"], -32602,
                "{endpoint:?} {name}: {reply}"
            );
            assert_eq!(reply["error"]["message"], "tool not found");
            assert!(reply.get("result").is_none());
        }
    }
    let legacy = post(&http, "/mcp", "tools/list", json!({})).await;
    assert_eq!(legacy.status(), StatusCode::NOT_FOUND);
    drop(http);
    stack.close().await;
}
