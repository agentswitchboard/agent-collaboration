use super::*;

#[tokio::test]
async fn installation_read_without_a_configured_peer_does_not_mint_an_identity() {
    let server = CollaborationMcpServer::catalog_only();
    assert!(server.application.installation_peer().is_none());
    let result = server
        .installation_show(super::super::Parameters(super::super::EmptyToolInput {}))
        .await;
    assert_eq!(result.is_error, Some(true));
    let error = result
        .structured_content
        .expect("installation unavailable result");
    assert_eq!(error["effect"], "none");
    assert!(!error.to_string().contains("peerId"));
    assert!(server.application.installation_peer().is_none());
}

#[test]
fn inspect_tool_exposes_native_rejection_message() {
    let message = "native thread is unreadable: fixture refusal";
    let rejection: Result<collaboration_protocol::NativeInspectResult, _> = Err(
        collaboration_service::collaboration_application::NativeSessionFailure::NativeRejected {
            stage: collaboration_service::collaboration_application::NativeSessionStage::Inspect,
            message: message.to_owned(),
            reason: collaboration_protocol::DeliveryRejectionReason::Unknown,
            next_action: collaboration_protocol::DeliveryNextAction::InspectTarget,
            native_code: Some(-32600),
        },
    );

    let result = super::super::application_result(rejection, OperationEffect::None);

    assert_eq!(result.is_error, Some(true));
    let structured = result.structured_content.expect("structured rejection");
    assert_eq!(structured["message"], message);
    assert_eq!(structured["data"]["message"], message);
    assert_eq!(structured["serviceKind"], "nativeRejected");
    assert_eq!(structured["effect"], "none");
}

#[tokio::test]
async fn inspect_without_a_codex_backend_is_a_typed_unavailable_error() {
    let server = CollaborationMcpServer::catalog_only();
    let target: collaboration_protocol::SessionRef =
        serde_json::from_value(fixture_session("codex-local", "requested-thread")).expect("target");

    let result = server
        .session_inspect(super::super::Parameters(
            collaboration_protocol::NativeInspectParams { target },
        ))
        .await;

    assert_eq!(result.is_error, Some(true));
    let structured = result.structured_content.expect("structured rejection");
    assert_eq!(structured["kind"], "rejected");
    assert_eq!(structured["effect"], "none");
}

/// Each endpoint's golden success schemas: its file name and the bytes it holds.
const SUCCESS_SCHEMA_SNAPSHOTS: [(collaboration_protocol::McpEndpoint, &str, &str); 3] = [
    (
        collaboration_protocol::McpEndpoint::Session,
        "session_success_schemas.json",
        include_str!("../snapshots/session_success_schemas.json"),
    ),
    (
        collaboration_protocol::McpEndpoint::Coordination,
        "coordination_success_schemas.json",
        include_str!("../snapshots/coordination_success_schemas.json"),
    ),
    (
        collaboration_protocol::McpEndpoint::Workspace,
        "workspace_success_schemas.json",
        include_str!("../snapshots/workspace_success_schemas.json"),
    ),
];

fn resolved_success_schemas(
    endpoint: collaboration_protocol::McpEndpoint,
) -> std::collections::BTreeMap<String, Value> {
    super::super::ToolSurface::new(endpoint, None)
        .tools()
        .iter()
        // The session read and command tools answer their contracts' own reply types, not the
        // MCP tool output union these goldens hold (`mac-cutover/DEL-15`, Lead decision G2;
        // `mac-cutover/DEL-16`); their schemas are pinned to those types in
        // `session_read_http_tests` and the integration target's `session_command_http`.
        .filter(|tool| {
            !tool.name.starts_with("session_read_")
                && super::super::session_command_tools::SessionCommandTool::named(&tool.name)
                    .is_none()
        })
        .cloned()
        .filter_map(|tool| {
            tool.output_schema.map(|schema| {
                let union = Value::Object((*schema).clone());
                let reference = union["anyOf"][0]["$ref"]
                    .as_str()
                    .expect("success branch reference");
                let definition_name = reference
                    .strip_prefix("#/$defs/")
                    .expect("local success definition");
                let mut success = union["$defs"][definition_name]
                    .as_object()
                    .expect("success definition object")
                    .clone();
                success.insert("$schema".to_owned(), union["$schema"].clone());
                success.insert(
                    "title".to_owned(),
                    Value::String(definition_name.to_owned()),
                );
                success
                    .entry("type".to_owned())
                    .or_insert_with(|| Value::String("object".to_owned()));
                let definitions = union["$defs"]
                    .as_object()
                    .expect("union definitions")
                    .iter()
                    .filter(|(name, _)| {
                        name.as_str() != definition_name && name.as_str() != "McpToolError"
                    })
                    .map(|(name, definition)| (name.clone(), definition.clone()))
                    .collect::<serde_json::Map<_, _>>();
                if !definitions.is_empty() {
                    success.insert("$defs".to_owned(), Value::Object(definitions));
                }
                (tool.name.to_string(), Value::Object(success))
            })
        })
        .collect::<std::collections::BTreeMap<_, _>>()
}

fn export_success_schemas(schemas: &std::collections::BTreeMap<String, Value>) -> String {
    let entries = schemas
        .iter()
        .enumerate()
        .map(|(index, (name, schema))| {
            let comma = if index + 1 < schemas.len() { "," } else { "" };
            format!(
                "{}:{}{}",
                serde_json::to_string(name).expect("tool name JSON"),
                serde_json::to_string(schema).expect("tool schema JSON"),
                comma
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("{{\n{entries}\n}}\n")
}

#[test]
fn each_endpoint_s_success_schema_branches_match_its_golden_snapshot() {
    // Set UPDATE_MAIN_SUCCESS_SCHEMA_SNAPSHOT=1 to refresh from each endpoint's tool catalog.
    let mut total = 0;
    for (endpoint, file_name, snapshot) in SUCCESS_SCHEMA_SNAPSHOTS {
        // Arrange
        let actual = resolved_success_schemas(endpoint);
        if std::env::var_os("UPDATE_MAIN_SUCCESS_SCHEMA_SNAPSHOT").is_some() {
            let snapshot_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/mcp_server/snapshots")
                .join(file_name);
            std::fs::write(snapshot_path, export_success_schemas(&actual))
                .expect("write resolved MCP success schemas");
            continue;
        }

        // Act
        let expected: std::collections::BTreeMap<String, Value> =
            serde_json::from_str(snapshot).expect("endpoint success schema snapshot");

        // Assert
        assert_eq!(actual.len(), expected.len(), "{endpoint:?}");
        total += actual.len();
        for (name, success) in actual {
            assert_eq!(
                success, expected[&name],
                "{endpoint:?} {name} success schema drifted"
            );
        }
    }
    if std::env::var_os("UPDATE_MAIN_SUCCESS_SCHEMA_SNAPSHOT").is_none() {
        assert_eq!(total, 101);
    }
}

#[test]
fn each_endpoint_s_success_schema_keeps_export_bytes() {
    for (endpoint, file_name, snapshot) in SUCCESS_SCHEMA_SNAPSHOTS {
        // Act
        let exported = export_success_schemas(&resolved_success_schemas(endpoint));

        // Assert
        assert!(
            exported == snapshot,
            "{file_name} success schema export bytes drifted"
        );
    }
}

/// Oracle: the closed catalog a harness trusts as the Router's own tools is
/// exactly the tools each endpoint lists, each on one endpoint only.
#[test]
fn each_endpoint_s_tool_catalog_is_exactly_what_it_lists() {
    let mut seen = std::collections::BTreeSet::new();
    for endpoint in collaboration_protocol::McpEndpoint::WITH_ROUTER_TOOLS {
        let catalog = crate::endpoint_tool_names(endpoint);
        let listed: Vec<String> = {
            let mut names: Vec<String> = super::super::ToolSurface::new(endpoint, None)
                .tools()
                .iter()
                .map(|tool| tool.name.to_string())
                .collect();
            names.sort();
            names
        };

        assert_eq!(catalog, listed, "{endpoint:?}");
        assert!(!catalog.is_empty(), "{endpoint:?}");
        for name in catalog {
            assert!(seen.insert(name.clone()), "{name} on two endpoints");
        }
    }
}
