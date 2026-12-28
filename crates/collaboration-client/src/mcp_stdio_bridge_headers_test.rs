use super::post_headers;
use reqwest::header::HeaderValue;
use serde_json::json;

#[test]
fn initialized_client_keeps_exactly_the_legacy_headers() {
    let call = json!({"id":1, "method":"tools/call", "params":{"name":"installation_show"}});
    let version = HeaderValue::from_static("2025-11-25");

    let headers = post_headers(Some(&call), Some(version));

    assert_eq!(headers.len(), 3);
    assert_eq!(headers["content-type"].as_bytes(), b"application/json");
    assert_eq!(
        headers["accept"].as_bytes(),
        b"application/json, text/event-stream"
    );
    assert_eq!(headers["mcp-protocol-version"].as_bytes(), b"2025-11-25");
}

#[test]
fn discovery_overrides_the_initialized_version_without_adding_a_name() {
    let discover = json!({"id":1, "method":"server/discover", "params":{
        "_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}
    }});

    let headers = post_headers(
        Some(&discover),
        Some(HeaderValue::from_static("2025-06-18")),
    );

    assert_eq!(headers["mcp-protocol-version"], "2026-07-28");
    assert_eq!(headers["mcp-method"], "server/discover");
    assert!(!headers.contains_key("mcp-name"));
}

#[test]
fn each_named_method_uses_its_own_parameter() {
    for (method, expected) in [
        ("tools/call", "lookup"),
        ("prompts/get", "lookup"),
        ("resources/read", "file:///notes"),
        ("resources/subscribe", "file:///notes"),
        ("resources/unsubscribe", "file:///notes"),
        ("tasks/get", "task-1"),
        ("tasks/update", "task-1"),
        ("tasks/cancel", "task-1"),
    ] {
        let request = json!({"id":1, "method":method, "params":{
            "_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"},
            "name":"lookup", "uri":"file:///notes", "taskId":"task-1"
        }});

        let headers = post_headers(Some(&request), None);

        assert_eq!(headers["mcp-method"], method);
        assert_eq!(headers["mcp-name"], expected, "{method}");
    }
}

#[test]
fn names_that_would_change_in_transit_are_wrapped_once() {
    for (uri, expected) in [
        ("file:///café", "=?base64?ZmlsZTovLy9jYWbDqQ==?="),
        (" x", "=?base64?IHg=?="),
        ("x ", "=?base64?eCA=?="),
        ("x\ty", "=?base64?eAl5?="),
        ("=?base64?QQ==?=", "=?base64?PT9iYXNlNjQ/UVE9PT89?="),
    ] {
        let request = json!({"id":1, "method":"resources/read", "params":{
            "_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}, "uri":uri
        }});

        let headers = post_headers(Some(&request), None);

        assert_eq!(headers["mcp-name"], expected, "{uri:?}");
    }
}

#[test]
fn unknown_version_reaches_the_endpoint_verbatim() {
    let request = json!({"id":1, "method":"tools/list", "params":{
        "_meta":{"io.modelcontextprotocol/protocolVersion":"2099-12-31"}
    }});

    let headers = post_headers(Some(&request), None);

    assert_eq!(headers["mcp-protocol-version"], "2099-12-31");
    assert_eq!(headers["mcp-method"], "tools/list");
}

#[test]
fn invalid_headers_are_omitted_without_substitution() {
    let request = json!({"id":1, "method":"tools/list", "params":{
        "_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28\r\n"}
    }});
    let invalid_method = json!({"id":2, "method":"tools/\nlist", "params":{
        "_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}
    }});

    let headers = post_headers(Some(&request), Some(HeaderValue::from_static("2025-11-25")));
    let method_headers = post_headers(Some(&invalid_method), None);

    assert!(!headers.contains_key("mcp-protocol-version"));
    assert!(!method_headers.contains_key("mcp-method"));
    assert_eq!(method_headers["mcp-protocol-version"], "2026-07-28");
}
