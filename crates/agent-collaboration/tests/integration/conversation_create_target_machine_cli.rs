//! `conversation create --target-machine-id` sends the Router a cross-Mac create: the
//! served API answers it on its remote route, which needs an authenticated Hop 1 session,
//! while the same command without the flag asks for a local session.
use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_service::ApplicationFixture;
use std::{os::unix::fs::PermissionsExt as _, path::Path, process::Output};

const SESSION: &str = "019a0000-0000-7000-8000-0000000c2001";
const TARGET_MACHINE: &str = "019a0000-0000-7000-8000-0000000c2004";

const LOCAL_SERVICE: &str = "019a0000-0000-7000-8000-0000000c2002";
/// Mac B's Router service: a destination endpoint named by its exact `EndpointRef`.
const REMOTE_SERVICE: &str = "019a0000-0000-7000-8000-0000000c2005";

async fn create_as_claude_session(
    service_directory: &Path,
    target_machine: Option<&str>,
) -> Output {
    create_as_claude_session_on(service_directory, "claude-local", target_machine, &[]).await
}

#[expect(clippy::unwrap_used, reason = "the fixture CLI must launch")]
async fn create_as_claude_session_on(
    service_directory: &Path,
    endpoint: &str,
    target_machine: Option<&str>,
    extra: &[&str],
) -> Output {
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"));
    command
        .args([
            "conversation",
            "create",
            "--endpoint",
            endpoint,
            "--mode",
            "auto",
            "--access",
            "workspace-write",
            "--cwd",
            "/tmp",
            "--timeout-seconds",
            "5",
            "--json",
            "--service-directory",
        ])
        .arg(service_directory)
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env_remove("SWITCHBOARD_SESSION_ID")
        .env("CLAUDE_CODE_SESSION_ID", SESSION);
    if let Some(target_machine) = target_machine {
        command.args(["--target-machine-id", target_machine]);
    }
    command.args(extra);
    command.output().await.unwrap()
}

fn printed(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[tokio::test]
async fn the_target_machine_flag_takes_the_cross_mac_route() {
    // Arrange: a served API with no session authenticator, so every caller is unproven.
    let router_root = tempfile::tempdir_in("/tmp").unwrap();
    let service_directory = router_root.path().join("agent-communication");
    std::fs::create_dir(&service_directory).unwrap();
    std::fs::set_permissions(&service_directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    let application =
        ApplicationFixture::new(LOCAL_SERVICE, "019a0000-0000-7000-8000-0000000c2003")
            .unwrap()
            .build();
    let served = ServedCollaborationApi::start(&service_directory, application).unwrap();

    // Act
    let remote = create_as_claude_session(&service_directory, Some(TARGET_MACHINE)).await;
    let local = create_as_claude_session(&service_directory, None).await;

    // Assert: only the flagged command reached the cross-Mac route.
    let remote_output = format!(
        "{}{}",
        String::from_utf8_lossy(&remote.stdout),
        String::from_utf8_lossy(&remote.stderr)
    );
    assert_ne!(remote.status.code(), Some(0), "{remote_output}");
    assert!(
        remote_output.contains(
            "cross-Mac conversation creation requires an authenticated Hop 1 MCP session"
        ),
        "{remote_output}"
    );
    let local_output = format!(
        "{}{}",
        String::from_utf8_lossy(&local.stdout),
        String::from_utf8_lossy(&local.stderr)
    );
    assert!(!local_output.contains("cross-Mac"), "{local_output}");

    served.stop().await.unwrap();
}

#[tokio::test]
async fn a_cross_mac_create_names_the_destination_endpoint_and_a_creator_on_this_mac() {
    // Arrange: a served API with no session authenticator, and Mac B's exact EndpointRef.
    let router_root = tempfile::tempdir_in("/tmp").unwrap();
    let service_directory = router_root.path().join("agent-communication");
    std::fs::create_dir(&service_directory).unwrap();
    std::fs::set_permissions(&service_directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    let application =
        ApplicationFixture::new(LOCAL_SERVICE, "019a0000-0000-7000-8000-0000000c2003")
            .unwrap()
            .build();
    let served = ServedCollaborationApi::start(&service_directory, application).unwrap();
    let destination = format!(r#"{{"serviceId":"{REMOTE_SERVICE}","endpointId":"claude-local"}}"#);
    let local_creator = format!(
        r#"{{"endpoint":{{"serviceId":"{LOCAL_SERVICE}","endpointId":"claude-local"}},"sessionId":"{SESSION}"}}"#
    );

    // Act: once with the default creator, once with an explicit local `--from`.
    let defaulted =
        create_as_claude_session_on(&service_directory, &destination, Some(TARGET_MACHINE), &[])
            .await;
    let explicit = create_as_claude_session_on(
        &service_directory,
        &destination,
        Some(TARGET_MACHINE),
        &["--from", &local_creator],
    )
    .await;
    let remote_creator = create_as_claude_session_on(
        &service_directory,
        &destination,
        Some(TARGET_MACHINE),
        &[
            "--from",
            &local_creator.replace(LOCAL_SERVICE, REMOTE_SERVICE),
        ],
    )
    .await;

    // Assert: both local creators pass the CLI's own checks and reach the Router's
    // cross-Mac route; a creator on the destination's service is refused before any call.
    for output in [&defaulted, &explicit] {
        let text = printed(output);
        assert!(
            text.contains(
                "cross-Mac conversation creation requires an authenticated Hop 1 MCP session"
            ),
            "{text}"
        );
    }
    let text = printed(&remote_creator);
    assert_ne!(remote_creator.status.code(), Some(0), "{text}");
    assert!(
        text.contains("the creator and approver must be sessions on this Mac's Router"),
        "{text}"
    );

    served.stop().await.unwrap();
}

#[tokio::test]
async fn the_target_machine_flag_refuses_codex_only_fork_options() {
    // Arrange: no service is needed; argument parsing refuses the combination.
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args([
            "conversation",
            "create",
            "--endpoint",
            "claude-local",
            "--access",
            "workspace-write",
            "--cwd",
            "/tmp",
            "--fork",
            "parent",
            "--target-machine-id",
            TARGET_MACHINE,
        ])
        .output()
        .await
        .unwrap();

    // Assert
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("--target-machine-id"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn workspace_commands_reach_the_authenticated_route_with_plain_addresses() {
    let root = tempfile::Builder::new()
        .prefix("")
        .rand_bytes(4)
        .tempdir()
        .unwrap();
    let directory = root.path().to_owned();

    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    let app = ApplicationFixture::new(LOCAL_SERVICE, "019a0000-0000-7000-8000-0000000c2003")
        .unwrap()
        .build();
    let served = ServedCollaborationApi::start(&directory, app).unwrap();
    let exact = format!(r#"{{"machineId":"{TARGET_MACHINE}","sessionId":"worker"}}"#);
    for args in [
        vec!["sessions", "list", "--machine", TARGET_MACHINE],
        vec!["sessions", "list", "--all-machines", "--all"],
        vec![
            "conversation",
            "prompt",
            "--to",
            "worker",
            "--target-machine-id",
            TARGET_MACHINE,
            "--text",
            "hello",
        ],
        vec![
            "conversation",
            "prompt",
            "--to",
            &exact,
            "--target-machine-id",
            TARGET_MACHINE,
            "--text",
            "hello",
        ],
        vec![
            "conversation",
            "close",
            "worker",
            "--target-machine-id",
            TARGET_MACHINE,
        ],
        vec![
            "conversation",
            "reopen",
            "worker",
            "--target-machine-id",
            TARGET_MACHINE,
        ],
        vec![
            "conversation",
            "prompt",
            "--to",
            "worker",
            "--text",
            "hello",
        ],
    ] {
        let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
            .args(&args)
            .args(["--json", "--service-directory"])
            .arg(&directory)
            .env_remove("CODEX_THREAD_ID")
            .env_remove("CURSOR_CONVERSATION_ID")
            .env_remove("ANTIGRAVITY_CONVERSATION_ID")
            .env_remove("SWITCHBOARD_SESSION_ID")
            .env("CLAUDE_CODE_SESSION_ID", SESSION)
            .output()
            .await
            .unwrap();
        let text = printed(&output);
        if !args.contains(&"--target-machine-id") && args[0] == "conversation" {
            assert_eq!(output.status.code(), Some(2), "{text}");
            assert!(text.contains("SessionRef"), "{text}");
        } else {
            assert_eq!(output.status.code(), Some(4), "{args:?} {text}");
            assert!(
                text.contains("authenticationRequired") || text.contains("notAuthorized"),
                "{args:?} {text}"
            );
        }
    }
    for extra in [&[][..], &["--session-kind", "ordinary"][..]] {
        let output =
            create_as_claude_session_on(&directory, "claude-local", Some(TARGET_MACHINE), extra)
                .await;
        assert!(
            printed(&output).contains(
                "cross-Mac conversation creation requires an authenticated Hop 1 MCP session"
            ),
            "{}",
            printed(&output)
        );
    }
    served.stop().await.unwrap();
}
