//! A compiled chat asks for admission without selecting a workspace.
use codex_router_host::{
    HostCoordinationPaths, HostInstance, HostInteractiveSessionBearers, serve_one_operator_exchange,
};
use codex_router_secret_store::{
    data_key_custody::KeychainDataKeyCustody, test_support::DeterministicTestKeychainAccess,
};
use collaboration_central_conformance::{
    session_link_scenarios::SESSION_WORKSPACE, signin_fixtures::OWNER,
};
use collaboration_central_tokio::test_support::start_session_link_fixture;
use collaboration_service::SessionMcpTokenRegistry;
use serde_json::Value;
use std::{
    path::Path,
    process::Stdio,
    sync::{Arc, OnceLock},
};
use switchboard_message_system::test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient};
use switchboard_session_registration::{
    InteractiveSessionAdmissionService, InteractiveSessionCredentials, WorkspacePreferences,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};

fn command(root: &Path, args: &[&str]) -> std::io::Result<Command> {
    let mut command = Command::new(
        std::env::var_os("CODEX_ROUTER_BINARY")
            .ok_or_else(|| std::io::Error::other("set CODEX_ROUTER_BINARY to the signed CLI"))?,
    );
    command
        .arg("session")
        .args(args)
        .args(["--json", "--router-root"])
        .arg(root)
        .env("HOME", root)
        .env("CODEX_THREAD_ID", "d136-direct")
        .env_remove("SWITCHBOARD_SESSION_ID")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env("OTEL_SDK_DISABLED", "true")
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    Ok(command)
}

#[tokio::test]
#[ignore = "requires signed CODEX_ROUTER_BINARY"]
async fn d136_pending_is_flushed_before_approval_and_restart_keeps_one_binding() {
    let clock = Arc::new(router_clock::ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll_for_owner(
        central.root_path(),
        "m",
        clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, bearer) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000df12")
                .await
                .unwrap();
            central_ref
                .allow_session_workspace(machine.as_str())
                .await
                .unwrap();
            (
                enrollment.parse().unwrap(),
                switchboard_machine_enrollment::SecretValue::new(bearer).unwrap(),
            )
        },
        Some(OWNER.parse().unwrap()),
    )
    .await;
    let root = enrolled.root();
    let dial = switchboard_central_link::DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    let mac = enrolled
        .start(
            dial,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    let instance = HostInstance::acquire(HostCoordinationPaths::for_router_root(root)).unwrap();
    let mut original = None;
    for first in [true, false] {
        let credentials = Arc::new(tokio::sync::Mutex::new(
            switchboard_credentials_store::CredentialsStore::open_in_directory(root)
                .await
                .unwrap(),
        ));
        let sessions = InteractiveSessionCredentials::new(
            mac.system.central_calls(),
            KeychainDataKeyCustody::with_keychain(
                root.join("secrets"),
                Arc::new(DeterministicTestKeychainAccess),
            ),
            credentials,
            None,
            clock.clone(),
        );
        let service = Arc::new(
            InteractiveSessionAdmissionService::new(
                Arc::new(OnceLock::from(sessions.clone())),
                Arc::new(HostInteractiveSessionBearers::new(
                    Arc::new(SessionMcpTokenRegistry::new()),
                    root.to_owned(),
                )),
                "019f0000-0000-7000-8000-00000000df13"
                    .to_owned()
                    .try_into()
                    .unwrap(),
                tokio_util::sync::CancellationToken::new(),
            )
            .with_workspace_preferences(WorkspacePreferences::new(root, false)),
        );
        service.reload_bearers().await.unwrap();
        let defaults = async |args: &[&str], exchanges: usize| -> Value {
            let child = command(root, args).unwrap().spawn().unwrap();
            for _ in 0..exchanges {
                serve_one_operator_exchange(&instance, root, Some(service.clone())).await;
            }
            let output = child.wait_with_output().await.unwrap();
            assert!(output.status.success());
            serde_json::from_slice(&output.stdout).unwrap()
        };
        if first {
            for n in 0..8 {
                let folder = root.join(format!("folder-{n}"));
                std::fs::create_dir(&folder).unwrap();
                let set = defaults(
                    &[
                        "default-workspace",
                        "set",
                        SESSION_WORKSPACE,
                        "--folder",
                        folder.to_str().unwrap(),
                    ],
                    1,
                )
                .await;
                assert_eq!(set["result"], "set");
            }
            let set = defaults(&["default-workspace", "set", SESSION_WORKSPACE], 1).await;
            assert_eq!(set["result"], "set");
        } else {
            let shown = defaults(&["default-workspace", "show"], 2).await;
            let page = &shown["page"];
            assert_eq!(page["macDefault"], SESSION_WORKSPACE);
            assert_eq!(page["selection"]["Ok"]["workspaceSource"], "singleAllowed");
            assert_eq!(page["entries"].as_array().unwrap().len(), 9);
            assert_eq!(page["total"], 9);
            assert!(page["next"].is_null());
            for expected in ["cleared", "notSet"] {
                let cleared = defaults(&["default-workspace", "clear"], 1).await;
                assert_eq!(cleared["result"], expected);
            }
        }
        let mut cmd = command(root, &["admit"]).unwrap();
        if first {
            cmd.arg("--wait");
        }
        let mut child = cmd.spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let serve =
            async || serve_one_operator_exchange(&instance, root, Some(service.clone())).await;
        serve().await;
        serve().await;
        let line =
            async |lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>| -> Value {
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap()
            };
        if first {
            let pending = line(&mut lines).await;
            assert_eq!(pending["workspaceSource"], "singleAllowed");
            assert_eq!(pending["workspaceId"], SESSION_WORKSPACE);
            let id = pending["approvalId"].as_str().unwrap();
            assert_eq!(
                pending["approvalUrl"],
                format!("https://sign-in.example/approvals/{id}")
            );
            assert!(
                !sessions
                    .holds_credential(&"d136-direct".parse().unwrap())
                    .await
                    .unwrap()
            );
            assert_eq!(
                std::fs::read_dir(root.join("mcp-tokens")).map_or(0, Iterator::count),
                0
            );
            central.approve_session_as_owner(id).await.unwrap();
            serve().await;
            serve().await;
        }
        let admitted = line(&mut lines).await;
        assert_eq!(admitted["alreadyAdmitted"], !first);
        assert_eq!(admitted["workspaceId"], SESSION_WORKSPACE);
        assert_eq!(
            admitted["workspaceSource"],
            if first {
                "approval"
            } else {
                "existingAdmission"
            }
        );
        assert_eq!(
            std::fs::read_dir(root.join("mcp-tokens")).unwrap().count(),
            1
        );
        assert!(
            sessions
                .holds_active_credential(&"d136-direct".parse().unwrap())
                .await
                .unwrap()
        );
        if let Some(prior) = original.replace(admitted["centralSessionId"].clone()) {
            assert_eq!(prior, admitted["centralSessionId"]);
        }
        assert!(child.wait().await.unwrap().success());
        assert!(lines.next_line().await.unwrap().is_none());
        if !first {
            use collaboration_central_conformance::session_link_scenarios::workspace_member_batch;
            const W2: &str = "019f0000-0000-7000-8000-000000000001";
            let runtime = central
                .host
                .central(&central.organization_id)
                .await
                .unwrap();
            for batch in [
                collaboration_central_conformance::router_managed_auto_join::maximum_directory_batch(enrolled.address.machine_id.as_str()),
                workspace_member_batch(W2, OWNER),
            ] {
                assert!(matches!(
                    runtime
                        .runtime()
                        .statement_host()
                        .run_batch(batch)
                        .await
                        .unwrap(),
                    central_storage::BatchOutcome::Applied { .. }
                ));
            }
            let shown = defaults(&["default-workspace", "show"], 65).await;
            let entries = shown["page"]["entries"].as_array().unwrap();
            assert_eq!(entries.len(), 520);
            for (index, entry) in entries.iter().take(511).enumerate() {
                assert_eq!(
                    entry["workspaceId"],
                    format!("019f0000-0000-7000-8000-{:012x}", index + 1)
                );
                assert_eq!(entry["name"].as_str().unwrap().len(), 256);
            }
            assert_eq!(entries[511]["workspaceId"], SESSION_WORKSPACE);
            for (args, kind) in [
                (vec!["admit", "--session", "undecided"], "ambiguous"),
                (
                    vec![
                        "default-workspace",
                        "set",
                        "019f0000-0000-7000-8000-00000000df18",
                    ],
                    "defaultNotAllowed",
                ),
            ] {
                let child = command(root, &args).unwrap().spawn().unwrap();
                serve().await;
                let output = child.wait_with_output().await.unwrap();
                assert!(!output.status.success());
                assert_eq!(
                    serde_json::from_slice::<Value>(&output.stdout).unwrap(),
                    serde_json::json!({"kind":kind,"allowedCount":512,"hint":"codex-router session default-workspace show"})
                );
            }
            let folder = root.join("folder-0");
            let first_id = lose_raise_terminal(&instance, root, &folder, &service)
                .await
                .unwrap();
            for args in [
                vec!["default-workspace", "set", W2],
                vec![
                    "default-workspace",
                    "set",
                    W2,
                    "--folder",
                    folder.to_str().unwrap(),
                ],
            ] {
                assert_eq!(defaults(&args, 1).await["result"], "set");
            }
            let retry = defaults(
                &[
                    "admit",
                    "--session",
                    "lost-raise",
                    "--workspace",
                    SESSION_WORKSPACE,
                ],
                2,
            )
            .await;
            assert_eq!(retry["workspaceSource"], "explicit");
            assert_eq!(retry["workspaceId"], SESSION_WORKSPACE);
            assert_eq!(retry["approvalId"], first_id);
            let resume = defaults(
                &[
                    "admit",
                    "--approval-id",
                    &first_id,
                    "--session",
                    "lost-raise",
                ],
                2,
            )
            .await;
            assert_eq!(resume["workspaceSource"], "approval");
            assert_eq!(resume["workspaceId"], SESSION_WORKSPACE);
            assert_eq!(resume["approvalId"], first_id);
            let rows=runtime.runtime().statement_host().read(central_storage::Statement{
                sql:"SELECT approval_id FROM durable_action_approvals WHERE kind='session_admission'",args:vec![]
            }).await.unwrap().rows;
            assert_eq!(
                rows.len(),
                2,
                "only the original and recovered chat may have a card"
            );
            assert_eq!(
                std::fs::read_dir(root.join("mcp-tokens")).unwrap().count(),
                1
            );
            assert!(
                !sessions
                    .holds_credential(&"lost-raise".parse().unwrap())
                    .await
                    .unwrap()
            );
        }
        service.retire().await;
    }
    assert_eq!(
        mac.system.close().await,
        switchboard_message_system::CloseReport::Closed
    );
    central.close().await.unwrap();
}

/// Relay selection, then drop only the terminal after Central actually created the card.
async fn lose_raise_terminal(
    instance: &HostInstance,
    root: &Path,
    folder: &Path,
    service: &Arc<InteractiveSessionAdmissionService>,
) -> Result<String, Box<dyn std::error::Error>> {
    use codex_router_host::{OperatorFrame, decode_operator_frame};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{UnixListener, UnixStream},
    };
    let relay = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")?;
    let listener =
        UnixListener::bind(HostCoordinationPaths::for_router_root(relay.path()).operator_socket())?;
    let child = command(relay.path(), &["admit", "--session", "lost-raise"])?
        .current_dir(folder)
        .spawn()?;
    let forward = async || -> std::io::Result<(UnixStream, Vec<u8>)> {
        let (mut client, _) = listener.accept().await?;
        let mut upstream =
            UnixStream::connect(HostCoordinationPaths::for_router_root(root).operator_socket())
                .await?;
        tokio::io::copy(&mut client, &mut upstream).await?;
        upstream.shutdown().await?;
        let mut response = Vec::new();
        upstream.read_to_end(&mut response).await?;
        Ok((client, response))
    };
    let serve = async || -> std::io::Result<()> {
        serve_one_operator_exchange(instance, root, Some(service.clone())).await;
        Ok(())
    };
    let ((mut client, selection), ()) = tokio::try_join!(forward(), serve())?;
    client.write_all(&selection).await?;
    client.shutdown().await?;
    let ((client, terminal), ()) = tokio::try_join!(forward(), serve())?;
    let OperatorFrame::Terminal(frame) = decode_operator_frame(&terminal)? else {
        return Err("missing terminal".into());
    };
    let pending = frame
        .pending_session_admission()
        .ok_or("missing pending session")?;
    assert_eq!(pending.workspace_id, SESSION_WORKSPACE);
    drop(client);
    let output = child.wait_with_output().await?;
    assert!(!output.status.success());
    let lost: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(
        lost.get("outcome").and_then(Value::as_str),
        Some("uncertain")
    );
    assert_eq!(
        lost.get("workspaceSource").and_then(Value::as_str),
        Some("folderDefault")
    );
    assert_eq!(
        lost.get("workspaceId").and_then(Value::as_str),
        Some(SESSION_WORKSPACE)
    );
    assert!(lost.get("approvalId").is_none());
    Ok(pending.approval_id.clone())
}
