//! R17 through the real listener: three endpoints, each listing and calling only its group's
//! tools, no MCP session ID, and nothing served at the old single path.
use crate::api_test_harness::{ServedApi, TEST_PROTOCOL_VERSION, api_config, test_identity};
use collaboration_protocol::McpEndpoint;
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt as _;
use switchboard_coordination_ports::{schedule_tools::SCHEDULE_TOOLS, wake_tools::WAKE_TOOLS};

async fn served() -> (tempfile::TempDir, ServedApi) {
    // TCP needs no short socket path. Use the runner's writable temporary root.
    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .expect("private TCP fixture directory");
    let config = api_config(test_identity().build(), directory.path());
    let api = ServedApi::tcp(&config).await;
    (directory, api)
}

async fn listed_names(api: &ServedApi, endpoint: McpEndpoint) -> BTreeSet<String> {
    let (status, listed) = api
        .post_to(
            endpoint,
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
        )
        .await;
    assert!(status.is_success(), "{endpoint:?} tools/list: {status}");
    listed["result"]["tools"]
        .as_array()
        .expect("advertised tools")
        .iter()
        .map(|tool| tool["name"].as_str().expect("tool name").to_owned())
        .collect()
}

fn post_body(method: &str, params: &Value) -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})
}

fn initialize_params() -> Value {
    json!({
        "protocolVersion": TEST_PROTOCOL_VERSION,
        "capabilities": {},
        "clientInfo": {"name": "endpoint-routing", "version": "1"}
    })
}

#[tokio::test]
async fn each_endpoint_lists_only_its_group_s_tools() {
    // Arrange
    let (_directory, api) = served().await;

    // Act
    let session = listed_names(&api, McpEndpoint::Session).await;
    let coordination = listed_names(&api, McpEndpoint::Coordination).await;
    let workspace = listed_names(&api, McpEndpoint::Workspace).await;

    // Assert
    // Includes workspace_sessions_list on the session endpoint.
    assert_eq!(session.len(), 50, "{session:?}");
    assert_eq!(coordination.len(), 45, "{coordination:?}");
    assert_eq!(workspace.len(), 60, "{workspace:?}");
    assert_eq!(
        coordination,
        [
            "message_address",
            "message_inbox",
            "message_send",
            "message_status",
            "notice_cadence_set"
        ]
        .into_iter()
        .chain(WAKE_TOOLS.map(|(name, _)| name))
        .chain(SCHEDULE_TOOLS.map(|(name, _)| name))
        .chain(
            switchboard_coordination_ports::keep_warm_tools::KEEP_WARM_TOOLS.map(|(name, _)| name),
        )
        .chain(
            switchboard_coordination_ports::approval_tools::APPROVAL_TOOLS.map(|(name, _)| name),
        )
        .map(str::to_owned)
        .collect(),
    );
    assert!(session.is_disjoint(&coordination));
    assert!(session.is_disjoint(&workspace));
    assert!(coordination.is_disjoint(&workspace));
    for name in [
        "project_list",
        "deliverable_list",
        "issue_list",
        "role_list",
        "backlog_list",
        "thread_members_list",
        "reference_list",
        "board_search",
        "initiative_list",
        "initiative_show",
        "area_create",
        "area_update",
        "area_archive",
        "project_create",
        "project_update",
        "project_set_status",
        "deliverable_create",
        "deliverable_update",
        "deliverable_set_status",
        "thread_reopen",
        "initiative_create",
        "initiative_update",
        "initiative_set_status",
        "initiative_set_projects",
        "issue_create",
        "issue_update",
        "issue_set_status",
        "role_project_grant",
        "role_project_release",
        "role_deliverable_grant",
        "role_deliverable_release",
        "dependency_add",
        "dependency_remove",
        "backlog_add",
        "backlog_update",
        "backlog_remove",
        "backlog_close",
        "reference_add",
        "reference_remove",
        "reference_link_add",
        "reference_link_remove",
        "request_status",
        "thread_post",
        "work_trail_add",
        "work_trail_propose_owner_decision",
        "inbox_fetch",
    ] {
        assert!(workspace.contains(name), "workspace lists {name}");
    }
    for name in [
        "conversation_create",
        "conversation_reopen",
        "endpoints_list",
        "session_inspect",
        "workspace_sessions_list",
        "session_account_options",
        "session_account_switch",
        "session_capabilities",
        "session_files_find",
        "session_side_question",
        "session_side_question_cancel",
        "session_side_question_status",
        "session_side_fork",
        "session_side_keep",
        "session_side_dispose",
        "session_side_status",
        "session_start_options",
        "session_settings_change",
    ] {
        assert!(session.contains(name), "session lists {name}");
    }
    api.stop().await;
}

#[tokio::test]
async fn a_tool_called_on_another_group_s_endpoint_is_an_unknown_tool() {
    // Arrange
    let (_directory, api) = served().await;
    let board_tools = [
        "project_list",
        "deliverable_list",
        "issue_list",
        "role_list",
        "backlog_list",
        "thread_members_list",
        "reference_list",
        "board_search",
        "initiative_list",
        "initiative_show",
        "area_create",
        "area_update",
        "area_archive",
        "project_create",
        "project_update",
        "project_set_status",
        "deliverable_create",
        "deliverable_update",
        "deliverable_set_status",
        "thread_reopen",
        "initiative_create",
        "initiative_update",
        "initiative_set_status",
        "initiative_set_projects",
        "issue_create",
        "issue_update",
        "issue_set_status",
        "role_project_grant",
        "role_project_release",
        "role_deliverable_grant",
        "role_deliverable_release",
        "dependency_add",
        "dependency_remove",
        "backlog_add",
        "backlog_update",
        "backlog_remove",
        "backlog_close",
        "reference_add",
        "reference_remove",
        "reference_link_add",
        "reference_link_remove",
    ];
    let cases = [
        (McpEndpoint::Session, "thread_post"),
        (McpEndpoint::Session, "message_send"),
        (McpEndpoint::Workspace, "endpoints_list"),
        (McpEndpoint::Coordination, "request_status"),
        (McpEndpoint::Session, "notice_cadence_set"),
        (McpEndpoint::Workspace, "notice_cadence_set"),
    ]
    .into_iter()
    .chain(board_tools.into_iter().flat_map(|tool| {
        [
            (McpEndpoint::Session, tool),
            (McpEndpoint::Coordination, tool),
        ]
    }))
    .chain(
        WAKE_TOOLS
            .into_iter()
            .chain(SCHEDULE_TOOLS)
            .flat_map(|(tool, _)| [(McpEndpoint::Session, tool), (McpEndpoint::Workspace, tool)]),
    );

    for (endpoint, tool) in cases {
        // Act
        let (_, answer) = api
            .post_to(
                endpoint,
                &post_body("tools/call", &json!({"name":tool,"arguments":{}})),
            )
            .await;

        // Assert: the same answer as a name this Router never had.
        assert_eq!(
            answer["error"]["code"], -32602,
            "{endpoint:?} {tool}: {answer}"
        );
        assert_eq!(
            answer["error"]["message"], "tool not found",
            "{endpoint:?} {tool}: {answer}"
        );
    }
    api.stop().await;
}

#[tokio::test]
async fn each_endpoint_names_its_own_server_and_issues_no_session_id() {
    // Arrange
    let mut previous = None;
    for _ in 0..2 {
        let (_directory, api) = served().await;
        let client = reqwest::Client::new();
        let mut boot = None;
        for (endpoint, name) in [
            (McpEndpoint::Session, "codex-router-session"),
            (McpEndpoint::Coordination, "codex-router-coordination"),
            (McpEndpoint::Workspace, "codex-router-workspace"),
        ] {
            // Act
            let response = client
                .post(api.url(endpoint))
                .header(CONTENT_TYPE, "application/json")
                .header(ACCEPT, "application/json, text/event-stream")
                .header("mcp-protocol-version", TEST_PROTOCOL_VERSION)
                .json(&post_body("initialize", &initialize_params()))
                .send()
                .await
                .expect("initialize");

            // Assert
            assert!(response.status().is_success(), "{endpoint:?}");
            assert!(
                response.headers().get("mcp-session-id").is_none(),
                "{endpoint:?} issued an MCP session id"
            );
            let epoch = response
                .headers()
                .get("x-router-boot-epoch")
                .unwrap()
                .clone();
            assert_eq!(boot.get_or_insert(epoch.clone()), &epoch);
            let body: Value = response.json().await.expect("initialize answer");
            assert_eq!(
                body.pointer("/result/capabilities/tools/listChanged"),
                Some(&Value::Bool(true))
            );
            assert_eq!(body["result"]["serverInfo"]["name"], name, "{endpoint:?}");
        }
        assert_ne!(boot, previous);
        previous = boot;
        api.stop().await;
    }
}

#[tokio::test]
async fn nothing_is_served_at_the_single_mcp_path() {
    // Arrange
    let (_directory, api) = served().await;
    let single_path = api
        .url(McpEndpoint::Session)
        .replace(McpEndpoint::Session.path(), "/mcp");

    // Act
    let response = reqwest::Client::new()
        .post(single_path)
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .header("mcp-protocol-version", TEST_PROTOCOL_VERSION)
        .json(&post_body("tools/list", &json!({})))
        .send()
        .await
        .expect("POST /mcp");

    // Assert
    assert_eq!(response.status(), reqwest::StatusCode::NOT_FOUND);
    api.stop().await;
}
