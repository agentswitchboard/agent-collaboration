use super::*;
use serde_json::json;

/// Any port and path of a Router on this Mac counts: the person's settings can have an earlier
/// one. Everything else under our names is the person's own.
#[test]
fn an_entry_is_ours_only_with_an_address_of_a_router_on_this_mac() {
    let is_ours = |entry: &Value| json_server_url(entry).is_some_and(is_router_address_of_this_mac);
    for ours in [
        json!({"type": "http", "url": "http://127.0.0.1:28000/mcp/session"}),
        json!({"serverUrl": "http://localhost:28001/mcp/session"}),
        json!({"url": "http://127.0.0.1:28000/mcp"}),
        json!({"url": "http://[::1]:5/mcp/x"}),
    ] {
        assert!(is_ours(&ours), "{ours}");
    }
    for persons in [
        json!({"url": "https://127.0.0.1:28000/mcp/session"}),
        json!({"url": "http://127.0.0.1:28000/mcpx"}),
        json!({"url": "http://127.0.0.1:28000/v1"}),
        json!({"url": "http://192.168.1.4:28000/mcp/session"}),
        json!({"url": "http://127.0.0.1:x/mcp/session"}),
        json!({"command": "x", "url": "http://127.0.0.1:28000/mcp/session"}),
        json!({"url": "http://127.0.0.1:28000/mcp/session", "serverUrl": "http://127.0.0.1:28000/mcp/session"}),
        json!({"url": 3}),
        json!({}),
        json!(null),
    ] {
        assert!(!is_ours(&persons), "{persons}");
    }
}
