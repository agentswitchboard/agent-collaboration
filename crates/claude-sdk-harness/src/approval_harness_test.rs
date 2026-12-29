use super::injected_router_tool;
use serde_json::{Value, json};

#[test]
fn only_the_exact_router_tool_on_an_injected_server_is_eligible() {
    let catalog = [("router".to_owned(), "inspect".to_owned())].into();
    let call = |source: &str, tool: &str| json!({"mcpServer":{"name":"router","source":source},"tool":tool});
    for source in ["sdk", "dynamic"] {
        assert!(injected_router_tool(
            &call(source, "mcp__router__inspect"),
            &catalog
        ));
        assert!(!injected_router_tool(
            &call(source, "mcp__router__inspect_more"),
            &catalog
        ));
        assert!(!injected_router_tool(
            &call(source, "mcp__other__inspect"),
            &catalog
        ));
    }
    for source in [
        "user", "project", "local", "plugin", "managed", "", "unknown",
    ] {
        assert!(!injected_router_tool(
            &call(source, "mcp__router__inspect"),
            &catalog
        ));
    }
    for data in [
        json!({"mcpServer":{"name":"router"},"tool":"mcp__router__inspect"}),
        json!({"mcpServer":{"name":"other","source":"dynamic"},"tool":"mcp__router__inspect"}),
        Value::Null,
    ] {
        assert!(!injected_router_tool(&data, &catalog));
    }
}
