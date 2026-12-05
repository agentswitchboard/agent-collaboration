use std::path::Path;

use super::{router_root_for_service_directory, token_files_for_service_directory};

#[test]
fn only_the_standard_service_directory_layout_yields_a_router_root() {
    assert_eq!(
        router_root_for_service_directory(Path::new("/home/.codex-router/agent-communication")),
        Some(Path::new("/home/.codex-router"))
    );
    assert_eq!(
        router_root_for_service_directory(Path::new("/elsewhere/custom-service")),
        None
    );
}

#[test]
fn a_session_token_lives_in_the_router_roots_token_directory() {
    let files =
        token_files_for_service_directory(Path::new("/home/.codex-router/agent-communication"))
            .unwrap();

    let path = files.path_for("019f0000-0000-7000-8000-000000000001");

    assert_eq!(
        path.parent(),
        Some(Path::new("/home/.codex-router/mcp-tokens"))
    );
    assert_ne!(files.path_for("Chat"), files.path_for("chat"));
}
