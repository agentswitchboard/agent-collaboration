use super::*;
use serde_json::json;

fn router() -> RouterEndpoints {
    RouterEndpoints::at(([127, 0, 0, 1], 28_000).into(), |tools| match tools {
        RouterTools::Session => "/mcp/session",
        RouterTools::Coordination => "/mcp/coordination",
        RouterTools::Workspace => "/mcp/workspace",
    })
}

#[test]
fn this_macs_router_is_known_by_every_name_of_the_mac_and_only_by_its_port() {
    let router = router();
    assert_eq!(
        router.url(RouterTools::Workspace),
        "http://127.0.0.1:28000/mcp/workspace"
    );
    for ours in [
        "http://127.0.0.1:28000/mcp/session",
        "http://localhost:28000/mcp",
        "HTTP://LOCALHOST:28000",
        "http://[::1]:28000/mcp/session?x=1",
    ] {
        assert!(router.serves(ours), "{ours}");
    }
    for other in [
        "http://127.0.0.1:28001/mcp/session",
        "http://127.0.0.1/mcp/session",
        "https://127.0.0.1:28000/mcp/session",
        "http://example.com:28000/mcp/session",
        "http://localhost.example.com:28000/mcp",
        "http://127.0.0.1:28000@example.com:80/mcp",
        "127.0.0.1:28000",
        "",
    ] {
        assert!(!router.serves(other), "{other}");
    }
}

#[test]
fn a_session_keeps_the_persons_servers_and_none_of_the_routers() {
    let all = json!({
        "agent-router-session": {"url": "http://127.0.0.1:1/old"},
        "router-workspace": {"command": "x"},
        "agent-router-connectors": {},
        "my-router": {"type": "http", "url": "http://localhost:28000/mcp/session"},
        "bridge": {"command": "agent-collaboration", "args": ["mcp", "--url", "http://127.0.0.1:28000/mcp/session"]},
        "gemini-form": {"serverUrl": "http://127.0.0.1:28000/mcp/workspace"},
        "agent-router": {"url": "https://example.com/mcp"},
        "notes": {"command": "notes", "args": ["--port", 28000]},
        "odd": 3
    });
    let mut servers = all.as_object().unwrap().clone();
    drop_router_servers(&mut servers, Some(&router()));
    assert_eq!(
        servers.keys().collect::<Vec<_>>(),
        ["agent-router", "notes", "odd"]
    );
    for (name, kept) in &servers {
        assert_eq!(kept, &all[name], "{name} is as it was");
    }

    let mut names_only = all.as_object().unwrap().clone();
    drop_router_servers(&mut names_only, None);
    assert_eq!(names_only.len(), 6, "the address is not known");
}

#[test]
fn only_a_session_servers_cache_folder_is_taken_for_ours() {
    for ours in [
        "router-session_01234567",
        "router-coordination_89abcdef",
        "router-workspace_00000000",
        "agent-router-connectors_deadbeef",
    ] {
        assert!(is_antigravity_mcp_cache(ours), "{ours}");
    }
    for other in [
        "router-session",
        "router-session_0123456",
        "router-session_012345678",
        "router-session_ABCDEF01",
        "agent-router-session_01234567",
        "other_01234567",
        "",
    ] {
        assert!(!is_antigravity_mcp_cache(other), "{other}");
    }
}
