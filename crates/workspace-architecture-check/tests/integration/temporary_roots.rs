//! Force a repeated random leaf in two simultaneously live test processes.
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Command, Stdio},
};

#[test]
fn identical_seed_child() {
    if std::env::var_os("ROUTER_TEMP_ROOT_WITNESS").is_none() {
        return;
    }
    fastrand::seed(17);
    let leaf = format!("collision-{}", fastrand::u64(..));
    let path = std::env::temp_dir().join(leaf);
    std::fs::create_dir(&path).unwrap();
    for file in ["state.sqlite", "state.sqlite-wal", "state.sqlite-shm"] {
        std::fs::write(path.join(file), std::process::id().to_string()).unwrap();
    }
    println!("ROOT={}", path.display());
    std::io::stdout().flush().unwrap();
    std::io::stdin().read_exact(&mut [0]).unwrap();
    for file in ["state.sqlite", "state.sqlite-wal", "state.sqlite-shm"] {
        assert_eq!(
            std::fs::read_to_string(path.join(file)).unwrap(),
            std::process::id().to_string()
        );
        std::fs::remove_file(path.join(file)).unwrap();
    }
    std::fs::remove_dir(path).unwrap();
}

#[test]
fn identical_seeds_cannot_share_a_test_directory() {
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let script = if cfg!(target_os = "macos") {
        "cargo_debug_signing_runner.sh"
    } else {
        "cargo_linux_test_runner.sh"
    };
    let runner = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts")
        .join(script);
    let (_, module) = module_path!().split_once("::").unwrap();
    let spawn = || {
        Command::new(&runner)
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("{module}::identical_seed_child"),
                "--nocapture",
            ])
            .env("TMPDIR", root.path())
            .env("ROUTER_TEMP_ROOT_WITNESS", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let mut children = [spawn(), spawn()];
    let paths = children.each_mut().map(|child| {
        BufReader::new(child.stdout.as_mut().unwrap())
            .lines()
            .find_map(|line| {
                let line = line.unwrap();
                line.split_once("ROOT=")
                    .map(|(_, path)| std::path::PathBuf::from(path))
            })
            .expect("child must run and report its directory")
    });
    assert_eq!(paths[0].file_name(), paths[1].file_name());
    for path in &paths {
        assert!(path.starts_with(root.path()));
    }
    assert_ne!(paths[0].parent(), paths[1].parent());
    for mut child in children {
        child.stdin.take().unwrap().write_all(b"x").unwrap();
        assert!(child.wait().unwrap().success());
    }
}

#[test]
fn migrated_fixtures_use_private_roots() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for relative in [
        "crates/agent-collaboration/src/session_commands/stored_model_terminal_fixture.rs",
        "crates/agent-collaboration/src/session_contract_tests/session_test_support.rs",
        "crates/agent-session-inventory/src/session_commands/catalog_projection_tests.rs",
        "crates/agent-session-inventory/src/session_commands/picker_runtime_inventory_tests.rs",
        "crates/agent-session-inventory/src/session_commands/session_display_tests.rs",
        "crates/central-link-call-composition/src/composition_test_store.rs",
        "crates/codex-acp-adapter/src/session_creation/router_permission_profile_test.rs",
        "crates/codex-acp-adapter/src/session_creation/setup_validation_test.rs",
        "crates/codex-acp-adapter/tests/integration/acp_connection_dispatch.rs",
        "crates/codex-acp-adapter/tests/integration/cancellation_reload.rs",
        "crates/codex-acp-adapter/tests/integration/native_prompt_execution.rs",
        "crates/codex-acp-adapter/tests/integration/prompt_detach.rs",
        "crates/codex-acp-adapter/tests/integration/session_creation.rs",
        "crates/codex-acp-adapter/tests/integration/stored_session_listing.rs",
        "crates/codex-native-integration/src/router_tool_locations.rs",
        "crates/codex-native-integration/src/stored_repository_identity_tests.rs",
        "crates/codex-native-integration/tests/integration/native_executable_identity.rs",
        "crates/codex-router-auth/src/lib.rs",
        "crates/codex-router-auth/src/tests/openai_oauth_device_login_tests.rs",
        "crates/codex-router-cli/src/cli_contract_tests/cli_test_support.rs",
        "crates/codex-router-cli/src/credential_upkeep_worker/tests.rs",
        "crates/codex-router-cli/src/quota/quota_command_dispatch_test.rs",
        "crates/codex-router-cli/src/quota/quota_status_command_test.rs",
        "crates/codex-router-cli/src/quota_reset/quota_reset_loopback_harness.rs",
        "crates/codex-router-cli/tests/integration/compiled_cli_host_acceptance.rs",
        "crates/codex-router-host/tests/integration/collaboration_runtime.rs",
        "crates/codex-router-host/tests/integration/fixed_mcp_bind.rs",
        "crates/codex-router-host/tests/integration/host_replacement_failures.rs",
        "crates/codex-router-host/tests/integration/host_restart_signature/fixture.rs",
        "crates/codex-router-host/tests/integration/process_lifecycle.rs",
        "crates/codex-router-host/tests/integration/runtime_lifecycle.rs",
        "crates/codex-router-host/tests/integration/runtime_restart.rs",
        "crates/codex-router-host/tests/integration/singleton_authority.rs",
        "crates/codex-router-host/tests/support/update_reexec_fixture.rs",
        "crates/codex-router-proxy/src/account_selection/account_selection_tests/lease_wait_fixtures.rs",
        "crates/codex-router-proxy/src/claude_edge/server_pipeline_r12_tests.rs",
        "crates/codex-router-proxy/src/http_sse/tests.rs",
        "crates/codex-router-proxy/src/maintenance_actor/affinity_retention_tests.rs",
        "crates/codex-router-proxy/src/maintenance_actor/maintenance_behavior_tests.rs",
        "crates/codex-router-proxy/src/proxy_tests/test_identity_fixtures.rs",
        "crates/codex-router-proxy/src/server/tests_part3.rs",
        "crates/codex-router-proxy/src/websocket/forwarding_tests/credit-turn-test-support.rs",
        "crates/codex-router-quota-service/src/quota_reset/credential_authority_test.rs",
        "crates/codex-router-secret-store/src/account_credential_lock.rs",
        "crates/codex-router-secret-store/src/lib.rs",
        "crates/codex-router-state/src/account_migrations/tests/fixtures.rs",
        "crates/codex-router-state/src/credit_store/tests.rs",
        "crates/codex-router-state/src/selection_projection/selection_projection_tests.rs",
        "crates/codex-router-state/src/sqlite/quota_refresh_status_tests.rs",
        "crates/codex-router-state/src/state_tests/test_identity_fixtures.rs",
        "crates/codex-router-state/src/window_observation_tests.rs",
        "crates/codex-router-test-support/src/installed_codex/http_probe.rs",
        "crates/codex-router-test-support/src/route_native/fixture.rs",
        "crates/collaboration-client/src/session_catalog/tests/history_tests.rs",
        "crates/collaboration-client/src/session_catalog/tests/query_tests.rs",
        "crates/collaboration-client/src/session_catalog/tests/repository_tests.rs",
        "crates/collaboration-client/tests/integration/acp_rejection_lifecycle.rs",
        "crates/collaboration-client/tests/integration/session_history_special_files.rs",
        "crates/collaboration-client/tests/integration/stored_repository_scope.rs",
        "crates/collaboration-service/tests/integration/acp_listener_admission.rs",
        "crates/collaboration-service/tests/integration/acp_listener_socket_cleanup.rs",
        "crates/collaboration-service/tests/integration/codex_conversation_operation_inspection.rs",
        "crates/collaboration-service/tests/integration/local_listener.rs",
        "crates/collaboration-service/tests/integration/native_control_calls.rs",
        "crates/collaboration-service/tests/integration/native_inspect_permission_mode.rs",
        "crates/collaboration-service/tests/integration/native_listener_recovery.rs",
        "crates/collaboration-service/tests/integration/native_relay_handshake.rs",
        "crates/collaboration-service/tests/integration/provider_operation_store.rs",
        "crates/collaboration-service/tests/integration/service_identity_storage.rs",
        "crates/collaboration-service/tests/integration/stored_inventory_journal.rs",
        "crates/fleet-approvals/tests/integration/native_approval_store.rs",
        "crates/fleet-wakes/src/s4a_wake_service_store_test.rs",
        "crates/switchboard-local-peer-auth/src/macos_running_peer_test.rs",
        "crates/switchboard-local-peer-auth/src/macos_security_test.rs",
        "crates/switchboard-local-peer-auth/src/sealed_bundle_version_test.rs",
    ] {
        let source = std::fs::read_to_string(root.join(relative)).unwrap();
        let compact: String = source.split_whitespace().collect();
        assert!(
            !compact.contains("temp_dir().join("),
            "shared temporary path in {relative}"
        );
        assert!(
            !compact.contains(concat!("/tmp/", "router-acp-tests/")),
            "shared scratch root in {relative}"
        );
        assert!(
            !compact.contains("remove_dir_all("),
            "unowned recursive cleanup in {relative}"
        );
    }
}
