//! Original test roots retain their case namespaces.

#[path = "../../src/test_support/conversation_operation_recorder.rs"]
mod conversation_operation_recorder;
#[path = "../../src/test_support/native_permission_echo.rs"]
mod native_permission_echo;
#[path = "../../src/test_support/recording_scratch_scopes.rs"]
mod recording_scratch_scopes;

mod acp_connection_dispatch;
mod acp_connection_transport;
mod acp_frame_transport;
#[cfg(test)]
mod acp_served_n8_node_tap;
mod acp_server_request_routing;
mod assistant_text_projection;
mod cancellation_reload;
mod connection_negotiation;
mod history_projection;
#[cfg(feature = "test-support")]
mod managed_resume;
mod mcp_configuration;
#[cfg(test)]
#[path = "../../src/test_support/native_approval_peer.rs"]
mod native_approval_peer;
mod native_prompt_execution;
mod native_prompt_terminal;
#[cfg(test)]
mod permission_translation;
mod prompt_content_translation;
mod prompt_detach;
mod prompt_settlement;
mod session_creation;
mod stable_protocol_schema;
mod stored_session_listing;
mod tool_progress_projection;

#[cfg(test)]
fn private_scratch() -> (tempfile::TempDir, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let path = root
        .path()
        .join("scratch/session-00000000-0000-4000-8000-000000000099");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    (root, path)
}
