use codex_acp_adapter::{AcpSchemaCatalog, McpConfiguration};
use serde_json::json;

#[test]
fn stdio_mcp_configuration_preserves_arguments_and_compares_environment_by_name() {
    let mut schema = AcpSchemaCatalog::load().unwrap_or_else(|error| panic!("schema: {error}"));
    let server = json!({"name":"notes.server","command":"/usr/bin/example","args":["second","first"],"env":[{"name":"B","value":"2"},{"name":"A","value":"1"}]});
    let first = McpConfiguration::parse(&mut schema, std::slice::from_ref(&server))
        .unwrap_or_else(|error| panic!("parse: {error}"));
    let mut reordered = server;
    reordered["env"] = json!([{"name":"A","value":"1"},{"name":"B","value":"2"}]);
    let second = McpConfiguration::parse(&mut schema, &[reordered])
        .unwrap_or_else(|error| panic!("parse reordered: {error}"));
    assert!(first == second);
    let overrides = first
        .native_overrides(&serde_json::Map::new())
        .unwrap_or_else(|| panic!("overrides"));
    assert_eq!(
        overrides["mcp_servers"]["notes.server"]["args"],
        json!(["second", "first"])
    );
    assert_eq!(overrides["mcp_servers"]["notes.server"]["env"]["A"], "1");
    assert!(
        McpConfiguration::parse(&mut schema, &[])
            .unwrap_or_else(|error| panic!("empty: {error}"))
            .native_overrides(&serde_json::Map::new())
            .is_none()
    );
}

#[test]
fn duplicate_names_and_unsupported_transports_fail_without_dropping_requested_servers() {
    let mut schema = AcpSchemaCatalog::load().unwrap_or_else(|error| panic!("schema: {error}"));
    let server = json!({"name":"notes","command":"/usr/bin/example","args":[],"env":[]});
    assert!(McpConfiguration::parse(&mut schema, &[server.clone(), server.clone()]).is_err());
    let mut duplicate_env = server.clone();
    duplicate_env["env"] = json!([{"name":"A","value":"one"},{"name":"A","value":"two"}]);
    assert!(McpConfiguration::parse(&mut schema, &[duplicate_env]).is_err());
    assert!(
        McpConfiguration::parse(
            &mut schema,
            &[json!({"type":"sse","name":"remote","url":"https://example.invalid","headers":[]})]
        )
        .is_err()
    );
    let mut relative = server;
    relative["command"] = json!("relative-command");
    assert!(McpConfiguration::parse(&mut schema, &[relative]).is_err());
}

#[test]
fn settings_add_to_a_threads_server_and_name_one_that_it_has_from_elsewhere() {
    let mut schema = AcpSchemaCatalog::load().unwrap();
    let server = json!({"name":"own","command":"/usr/bin/example","args":["a"],"env":[]});
    let configuration = McpConfiguration::parse(&mut schema, &[server]).unwrap();
    let settings = json!({
        "own": {"default_tools_approval_mode": "approve"},
        "configured": {"url": "http://127.0.0.1:1/mcp", "enabled": false}
    });
    let settings = settings.as_object().unwrap();
    assert_eq!(
        configuration.native_overrides(settings),
        Some(json!({"mcp_servers": {
            "own": {"command": "/usr/bin/example", "args": ["a"], "env": {},
                "default_tools_approval_mode": "approve"},
            "configured": {"url": "http://127.0.0.1:1/mcp", "enabled": false}
        }}))
    );
    // Without them the thread is asked for exactly as before.
    assert_eq!(
        configuration.native_overrides(&serde_json::Map::new()),
        Some(json!({"mcp_servers": {
            "own": {"command": "/usr/bin/example", "args": ["a"], "env": {}}
        }}))
    );
}

#[test]
fn http_configuration_keeps_headers_and_thread_settings_and_rejects_ambiguous_inputs() {
    let mut schema = AcpSchemaCatalog::load().unwrap();
    let server = json!({"name":"remote","type":"http","url":"https://example.invalid","headers":[{"name":"Authorization","value":"Bearer fixture"}]});
    let config = McpConfiguration::parse(&mut schema, std::slice::from_ref(&server)).unwrap();
    let settings = json!({"remote":{"required":true}});
    assert_eq!(
        config.native_overrides(settings.as_object().unwrap()),
        Some(
            json!({"mcp_servers":{"remote":{"url":"https://example.invalid","http_headers":{"Authorization":"Bearer fixture"},"required":true}}})
        )
    );
    for (field, value) in [
        ("url", json!("file:///tmp")),
        ("url", json!("bad")),
        ("name", json!("a\u{0}b")),
        (
            "headers",
            json!([{"name":"A","value":"x"},{"name":"a","value":"y"}]),
        ),
        ("headers", json!([{"name":"A","value":"\r\n"}])),
    ] {
        let mut bad = server.clone();
        bad[field] = value;
        assert!(McpConfiguration::parse(&mut schema, &[bad]).is_err());
    }
    let stdio = json!({"name":"remote","command":"/bin/example","args":[],"env":[]});
    assert!(McpConfiguration::parse(&mut schema, &[server, stdio]).is_err());
}
