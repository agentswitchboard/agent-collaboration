//! Full access without the Mac owner's approval is refused (D1 R19, V34, as
//! approval-gated by D119 P1): a start or a mode change into Claude's
//! bypassPermissions is refused through the real client → API → supervisor
//! path, naming the approval it needs, and nothing reaches the agent.

#![expect(
    clippy::expect_used,
    reason = "A Host or fixture that cannot start or answer must fail its test."
)]

use crate::provider_conversation_submission::submit_provider_create;
use crate::provider_send_behaviour::{ComposedHost, recorded};
use codex_router_host::ExternalProviderLaunchBinding;
use collaboration_protocol::{
    ConversationCreateRequest, OperationId, ProviderRequestedPolicy, ProviderSettingName,
    ProviderSettingsFailureKind, ProviderSettingsSetRequest, ProviderWorkingDirectory,
    RouterAccess,
};
use std::path::Path;

const REFUSAL: &str = "the Mac owner's approval";

fn claude_recording(receipt: &Path) -> ExternalProviderLaunchBinding {
    ExternalProviderLaunchBinding::claude(
        node_test_fixture::node_executable().expect("Node"),
        vec![
            node_test_fixture::fixture_program("provider-steering-agent.ts")
                .to_string_lossy()
                .into_owned(),
            "send-race".to_owned(),
            receipt.display().to_string(),
        ],
    )
    .expect("Claude binding")
}

/// Oracle: D1 R19 and V34, "start ... with each full-access mode: refused ...;
/// nothing starts", with D119 P1 naming the Mac owner's approval as what it
/// needs: a Claude start naming bypassPermissions without one is refused, and
/// the agent never sees session/new.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_in_bypass_permissions_is_refused_and_nothing_starts() {
    // Arrange
    let staging = tempfile::tempdir().expect("receipt folder");
    let receipt = staging.path().join("wire.json");
    let host = ComposedHost::start(claude_recording(&receipt), "claude-local").await;
    let owner = ComposedHost::human("full-access-owner");

    // Act
    let refused = submit_provider_create(
        &host.client,
        ConversationCreateRequest {
            session_kind: None,
            work_roots: Vec::new(),
            settings: Some(collaboration_protocol::ProviderRequestedSettings {
                mode: Some("bypassPermissions".into()),
                ..collaboration_protocol::ProviderRequestedSettings::default()
            }),
            operation_id: OperationId::generate(),
            endpoint: host.endpoint.clone(),
            generation: None,
            working_directory: ProviderWorkingDirectory::try_from(
                host.root.path().display().to_string(),
            )
            .expect("working directory"),
            created_by: owner.clone(),
            approver: owner,
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },

            target_machine_id: None,
            full_access_approval_id: None,
        },
    )
    .await;
    let session_news = recorded(&receipt, "session/new");
    host.runtime.shutdown().await.expect("Host shutdown");

    // Assert
    let refusal = format!("{refused:?}");
    assert!(refused.is_err(), "the start is refused: {refusal}");
    assert!(
        refusal.contains("authenticationRequired") && refusal.contains(REFUSAL),
        "the refusal names the owner approval it needs: {refusal}"
    );
    assert_eq!(session_news, 0, "nothing starts at the agent");
}

/// Oracle: D76 — running-session settings authority:
/// - Owner may change all settings including Claude's `bypassPermissions` (even on sessions created by a Parent).
/// - Parent and Delegate (self) may change safe modes (`acceptEdits`, `default`), and are refused with `WrongActor`
///   on `bypassPermissions` before anything reaches the agent.
/// - Unrelated humans and unrelated sessions are refused with `WrongActor` on every setting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn running_session_settings_enforce_d76_owner_parent_delegate_authority() {
    use codex_router_host::{
        CollaborationRuntime, CollaborationRuntimeInputs, ExternalProviderStartup,
    };
    use collaboration_client::CollaborationClient;
    use collaboration_protocol::{ProviderIdentity, SessionId, SessionRef};
    use std::os::unix::fs::PermissionsExt as _;

    let staging = tempfile::tempdir().expect("receipt folder");
    let receipt = staging.path().join("observed.json");
    let root = tempfile::tempdir().expect("runtime root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private runtime root");

    let mut binding = ExternalProviderLaunchBinding::claude(
        node_test_fixture::node_executable().expect("Node"),
        vec![
            node_test_fixture::fixture_program("permission-mode-agent.ts")
                .to_string_lossy()
                .into_owned(),
            receipt.display().to_string(),
            "claude-with-bypass".to_owned(),
            "no-directories".to_owned(),
        ],
    )
    .expect("Claude binding");
    codex_router_test_support::global_claude_fixture::declare_global_claude_fixture(
        root.path(),
        &mut binding.launch.environment,
    )
    .expect("declare test-owned global Claude executable");

    let runtime = Box::pin(
        CollaborationRuntime::start_isolated_fixture_without_central_auth(
            CollaborationRuntimeInputs {
                mcp_stdio_bridge: None,
                directory: root.path().to_owned(),
                codex_home: root.path().to_owned(),
                backend_socket: root.path().join("backend.sock"),
                mcp_bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
                native_schema: None,
                peer_registry_directory: None,
                remote_control_server_name: None,
                owner_human_id: Some(
                    message_board::HumanId::try_from("d76-owner".to_owned())
                        .expect("owner human id"),
                ),
            },
            vec![ExternalProviderStartup::Launch(binding)],
        ),
    )
    .await
    .expect("collaboration runtime");
    let client = CollaborationClient::connect(root.path(), "d76-authority", "1")
        .await
        .expect("collaboration API client");
    let endpoint = client
        .list_endpoints()
        .await
        .expect("endpoint inventory")
        .endpoints
        .into_iter()
        .find(|endpoint| String::from(endpoint.endpoint.endpoint_id.clone()) == "claude-local")
        .expect("Claude endpoint")
        .endpoint;

    let parent_actor = ProviderIdentity::Session(SessionRef {
        endpoint: endpoint.clone(),
        session_id: SessionId::try_from("parent-session-1".to_owned()).expect("parent session id"),
    });
    let stranger_session = ProviderIdentity::Session(SessionRef {
        endpoint: endpoint.clone(),
        session_id: SessionId::try_from("stranger-session-9".to_owned())
            .expect("stranger session id"),
    });
    let stranger_human = ComposedHost::human("d76-stranger");
    let owner_actor = ComposedHost::human("d76-owner");

    // Parent session creates a Delegate session in a safe mode.
    let operation_id = OperationId::generate();
    submit_provider_create(
        &client,
        ConversationCreateRequest {
            session_kind: None,
            work_roots: Vec::new(),
            settings: Some(collaboration_protocol::ProviderRequestedSettings {
                mode: Some("default".into()),
                ..collaboration_protocol::ProviderRequestedSettings::default()
            }),
            operation_id: operation_id.clone(),
            endpoint: endpoint.clone(),
            generation: None,
            working_directory: ProviderWorkingDirectory::try_from(
                root.path().display().to_string(),
            )
            .expect("working directory"),
            created_by: parent_actor.clone(),
            approver: parent_actor.clone(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },

            target_machine_id: None,
            full_access_approval_id: None,
        },
    )
    .await
    .expect("create delegate session");
    let target = loop {
        let waited = client
            .wait_for_provider_conversation_operation(
                collaboration_protocol::ConversationOperationWaitRequest {
                    operation_id: operation_id.clone(),
                    timeout_seconds: collaboration_protocol::PositiveSeconds::try_from(10)
                        .expect("timeout"),
                },
            )
            .await
            .expect("wait create");
        if let collaboration_protocol::ConversationOperationWaitOutput::Available {
            settlement:
                collaboration_protocol::ConversationOperationSettlement::Created { target, .. },
        } = waited.output
        {
            break target;
        }
    };
    let delegate_actor = ProviderIdentity::Session(target.clone());

    let expect_wrong_actor = |result: Result<
        collaboration_protocol::ProviderSettingsResult,
        collaboration_client::ClientError,
    >,
                              context: &str| {
        let failure: collaboration_protocol::ProviderSettingsFailure = match result {
            Err(collaboration_client::ClientError::Rejected {
                data: Some(data), ..
            }) => serde_json::from_value(data).expect("typed settings failure"),
            other => panic!("{context}: expected WrongActor rejection, got {other:?}"),
        };
        assert_eq!(
            failure.kind,
            ProviderSettingsFailureKind::WrongActor,
            "{context}: {failure:?}"
        );
        failure
    };

    // 1. Unrelated Human and unrelated Session are refused with WrongActor (even on safe modes).
    expect_wrong_actor(
        client
            .set_provider_conversation_setting(ProviderSettingsSetRequest {
                target: target.clone(),
                actor: stranger_human.clone(),
                setting: ProviderSettingName::Mode,
                full_access_approval_id: None,
                value: "acceptEdits".to_owned(),
            })
            .await,
        "unrelated human safe mode",
    );
    expect_wrong_actor(
        client
            .set_provider_conversation_setting(ProviderSettingsSetRequest {
                target: target.clone(),
                actor: stranger_session.clone(),
                setting: ProviderSettingName::Mode,
                full_access_approval_id: None,
                value: "acceptEdits".to_owned(),
            })
            .await,
        "unrelated session safe mode",
    );

    // 2. Parent may change safe mode (`acceptEdits`), but is refused on `bypassPermissions`.
    let parent_safe = client
        .set_provider_conversation_setting(ProviderSettingsSetRequest {
            target: target.clone(),
            actor: parent_actor.clone(),
            setting: ProviderSettingName::Mode,
            full_access_approval_id: None,
            value: "acceptEdits".to_owned(),
        })
        .await
        .expect("Parent safe mode change must succeed");
    assert_eq!(
        parent_safe.effective_settings.mode.as_deref(),
        Some("acceptEdits")
    );
    let parent_bypass = expect_wrong_actor(
        client
            .set_provider_conversation_setting(ProviderSettingsSetRequest {
                target: target.clone(),
                actor: parent_actor,
                setting: ProviderSettingName::Mode,
                full_access_approval_id: None,
                value: "bypassPermissions".to_owned(),
            })
            .await,
        "parent bypassPermissions",
    );
    assert_eq!(
        parent_bypass.message,
        collaboration_contracts::OWNER_ONLY_FULL_ACCESS_REFUSAL,
        "parent bypass refusal must name the Owner or the owner approval: {parent_bypass:?}"
    );

    // 3. Delegate (self) may change safe mode (`plan`), but is refused on `bypassPermissions`.
    let delegate_safe = client
        .set_provider_conversation_setting(ProviderSettingsSetRequest {
            target: target.clone(),
            actor: delegate_actor.clone(),
            setting: ProviderSettingName::Mode,
            full_access_approval_id: None,
            value: "plan".to_owned(),
        })
        .await
        .expect("Delegate safe mode change must succeed");
    assert_eq!(
        delegate_safe.effective_settings.mode.as_deref(),
        Some("plan")
    );
    let delegate_bypass = expect_wrong_actor(
        client
            .set_provider_conversation_setting(ProviderSettingsSetRequest {
                target: target.clone(),
                actor: delegate_actor,
                setting: ProviderSettingName::Mode,
                full_access_approval_id: None,
                value: "bypassPermissions".to_owned(),
            })
            .await,
        "delegate bypassPermissions",
    );
    assert_eq!(
        delegate_bypass.message,
        collaboration_contracts::OWNER_ONLY_FULL_ACCESS_REFUSAL,
        "delegate bypass refusal must name the Owner or the owner approval: {delegate_bypass:?}"
    );

    // Verify ZERO bypassPermissions requests reached the agent before Owner asked.
    let observed_before_owner: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&receipt).expect("receipt")).expect("json");
    let bypass_before = observed_before_owner["modeRequests"]
        .as_array()
        .expect("modeRequests")
        .iter()
        .filter(|entry| entry["value"] == "bypassPermissions")
        .count();
    assert_eq!(
        bypass_before, 0,
        "no non-Owner bypassPermissions request may ever reach the agent"
    );

    // 3b. Model-facing LoopbackTcp MCP listener MUST refuse a forged Human Owner actor
    // (both for bypassPermissions and for safe modes) with WrongActor before reaching the agent.
    let manifest: collaboration_protocol::ServiceManifest = serde_json::from_slice(
        &std::fs::read(root.path().join("service.json")).expect("service manifest"),
    )
    .expect("parse service manifest");
    // The MCP client needs the TLS provider every process entry installs first.
    switchboard_outbound_tls::install_post_quantum_tls_provider().expect("TLS provider");
    let http = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("HTTP client");
    for mode_value in ["bypassPermissions", "acceptEdits"] {
        let tcp_request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "conversation_settings_set",
                "arguments": {
                    "target": target,
                    "actor": { "humanId": "d76-owner" },
                    "setting": "mode",
                    "value": mode_value
                }
            }
        });
        let tcp_bytes = http
            .post(&manifest.mcp.session.url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", "2025-11-25")
            .body(tcp_request.to_string())
            .send()
            .await
            .expect("LoopbackTcp MCP response")
            .error_for_status()
            .expect("HTTP 200")
            .bytes()
            .await
            .expect("response bytes");
        let answer: serde_json::Value =
            serde_json::from_slice(&tcp_bytes).expect("JSON-RPC payload");
        assert_eq!(
            answer["result"]["isError"], true,
            "LoopbackTcp must refuse forged Human Owner for {mode_value}: {answer}"
        );
        assert_eq!(
            answer["result"]["structuredContent"]["kind"].as_str(),
            Some("wrongActor"),
            "LoopbackTcp forged Human Owner must fail with wrongActor: {answer}"
        );
    }

    // 3c. A distinct Human who IS created_by & approver of a session MUST NOT be promoted
    // to Owner even over the authenticated 0600 Owner Unix socket.
    let other_creator = ComposedHost::human("other-human-creator");
    let other_op = OperationId::generate();
    submit_provider_create(
        &client,
        ConversationCreateRequest {
            session_kind: None,
            work_roots: Vec::new(),
            settings: Some(collaboration_protocol::ProviderRequestedSettings {
                mode: Some("default".into()),
                ..collaboration_protocol::ProviderRequestedSettings::default()
            }),
            operation_id: other_op.clone(),
            endpoint: endpoint.clone(),
            generation: None,
            working_directory: ProviderWorkingDirectory::try_from(
                root.path().display().to_string(),
            )
            .expect("working directory"),
            created_by: other_creator.clone(),
            approver: other_creator.clone(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },

            target_machine_id: None,
            full_access_approval_id: None,
        },
    )
    .await
    .expect("create other-human session");
    let other_target = loop {
        let waited = client
            .wait_for_provider_conversation_operation(
                collaboration_protocol::ConversationOperationWaitRequest {
                    operation_id: other_op.clone(),
                    timeout_seconds: collaboration_protocol::PositiveSeconds::try_from(10)
                        .expect("timeout"),
                },
            )
            .await
            .expect("wait create other");
        if let collaboration_protocol::ConversationOperationWaitOutput::Available {
            settlement:
                collaboration_protocol::ConversationOperationSettlement::Created { target, .. },
        } = waited.output
        {
            break target;
        }
    };
    expect_wrong_actor(
        client
            .set_provider_conversation_setting(ProviderSettingsSetRequest {
                target: other_target,
                actor: other_creator,
                setting: ProviderSettingName::Mode,
                full_access_approval_id: None,
                value: "bypassPermissions".to_owned(),
            })
            .await,
        "distinct Human creator must not be promoted to Owner",
    );

    let observed_still_before_owner: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&receipt).expect("receipt")).expect("json");
    let bypass_still_before = observed_still_before_owner["modeRequests"]
        .as_array()
        .expect("modeRequests")
        .iter()
        .filter(|entry| entry["value"] == "bypassPermissions")
        .count();
    assert_eq!(
        bypass_still_before, 0,
        "neither LoopbackTcp spoofing nor distinct Human creator may reach the agent with bypassPermissions"
    );

    // 4. Resolved Host Owner over the 0600 Owner Unix socket succeeds on `bypassPermissions`
    // even on a Parent-created session!
    let owner_bypass = client
        .set_provider_conversation_setting(ProviderSettingsSetRequest {
            target,
            actor: owner_actor,
            setting: ProviderSettingName::Mode,
            full_access_approval_id: None,
            value: "bypassPermissions".to_owned(),
        })
        .await
        .expect("Owner bypassPermissions must succeed on running Claude session");
    assert_eq!(
        owner_bypass.effective_settings.mode.as_deref(),
        Some("bypassPermissions")
    );

    let observed_after_owner: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&receipt).expect("receipt")).expect("json");
    let bypass_after = observed_after_owner["modeRequests"]
        .as_array()
        .expect("modeRequests")
        .iter()
        .filter(|entry| entry["value"] == "bypassPermissions")
        .count();
    assert_eq!(
        bypass_after, 1,
        "Owner bypassPermissions must reach the agent exactly once"
    );

    runtime.shutdown().await.expect("Host shutdown");
}
