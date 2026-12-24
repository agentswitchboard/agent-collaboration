use super::*;

#[test]
fn concrete_session_store_is_only_reachable_in_controller_tests() {
    let tree = format!("0{CONTROLLER} v1|\n1neutral v1|\n2switchboard-session-store v1|");
    let error = check_tree(CONTROLLER, "normal,build", &tree)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("neutral -> switchboard-session-store"),
        "{error}"
    );
    check_tree(CONTROLLER, "normal,build,dev", &tree).unwrap();
}

#[test]
fn controller_rejects_forbidden_edges_of_every_kind() {
    for (kind, name) in [
        (Normal, "acp-client-runtime"),
        (Normal, "codex-native-integration"),
        (Normal, "collaboration-runtime"),
        (Normal, "collaboration-mcp"),
        (Dev, "acp-client-runtime"),
        (Build, "collaboration-runtime"),
    ] {
        let err = direct(kind, name, true, false, "resolved")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(&format!("{CONTROLLER} -> {name}")) && err.contains(&format!("{kind:?}")),
            "{err}"
        );
    }
}

#[test]
fn inactive_optional_edge_cannot_hide_from_declarations() {
    let metadata = serde_json::json!({
    "workspace_members":["controller","mcp"],
    "packages":[
    {"id":"controller","name":CONTROLLER,"manifest_path":"/controller/Cargo.toml","dependencies":[
    {"name":"collaboration-mcp","optional":true,"path":"/mcp","features":[],"uses_default_features":true}
    ]},
    {"id":"mcp","name":"collaboration-mcp","manifest_path":"/mcp/Cargo.toml"}
    ],
    "resolve":{"nodes":[{"id":"controller","deps":[]}]}
    });
    let data: CargoMetadata = serde_json::from_value(metadata).unwrap();
    let err = check_metadata(&data).unwrap_err().to_string();
    assert!(
        err.contains("declared Normal edge switchboard-harness-controller -> collaboration-mcp"),
        "{err}"
    );
}

#[test]
fn provider_paths_cannot_return_to_controller() {
    let owner = "acp-client-runtime";
    for (edges, tail, expected) in [
        (
            "normal,build",
            "1switchboard-harness-controller v1|",
            "acp-client-runtime -> switchboard-harness-controller",
        ),
        (
            "normal,build",
            "1neutral v1|\n2switchboard-harness-controller v1|",
            "acp-client-runtime -> neutral -> switchboard-harness-controller",
        ),
        (
            "normal,dev",
            "1neutral v1|\n2switchboard-harness-controller v1|",
            "acp-client-runtime -> neutral -> switchboard-harness-controller",
        ),
    ] {
        let error = check_tree(owner, edges, &format!("0{owner} v1|\n{tail}"))
            .unwrap_err()
            .to_string();
        assert!(error.contains(expected), "{error}");
    }
}
#[test]
fn neutral_paths_pass_and_shipping_requires_real_controller_without_test_hooks() {
    direct(Normal, "router-clock", true, false, "resolved").unwrap();
    direct(Dev, "switchboard-session-store", true, false, "declared").unwrap();
    check_tree(
        CONTROLLER,
        "normal,build",
        "0switchboard-harness-controller v1|\n1router-clock v1|",
    )
    .unwrap();
    let cli = "codex-router-cli";
    let shipping =
        "0codex-router-cli v1|\n1codex-router-host v1|\n2switchboard-harness-controller v1|";
    check_tree(cli, "normal,build", shipping).unwrap();
    assert!(check_tree(cli, "normal,build", "0codex-router-cli v1|").is_err());
    for tail in [
        "test-support",
        "\n2acp-client-runtime v1|debug,test-support",
    ] {
        let error = check_tree(cli, "normal,build", &format!("{shipping}{tail}"))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("codex-router-host ->") && error.contains("test-support"),
            "{error}"
        );
    }
    for &name in FORBIDDEN.iter().chain(PROVIDERS) {
        let tree = format!("0{CONTROLLER} v1|\n1neutral v1|\n2{name} v1|");
        let error = check_tree(CONTROLLER, "normal,build,dev", &tree)
            .unwrap_err()
            .to_string();
        assert!(error.contains(&format!("neutral -> {name}")), "{error}");
    }
}
