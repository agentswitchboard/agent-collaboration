//! V10 case 5. Start configured agents against the joined stack's local Central.
#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "The joined journey stops at the first broken fixture precondition or unexpected wire outcome."
)]

use super::fixture::WireTap;
use super::fixture::{EnrolledFixtureKey, TwoMacRemoteCreateStack as Fixture};
use codex_router_host::{
    CollaborationRuntime, CollaborationRuntimeInputs, ExternalProviderSupervisor,
    HostMessageSystemFixture, MessageSystemTestStart,
};
use codex_router_secret_store::data_key_custody::KeychainDataKeyCustody;
use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_conformance::signin_fixtures::OWNER;
use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::{
    AgentProgram, ConversationCloseRequest, ConversationCreateRequest, ConversationLoadRequest,
    ConversationOperationFailureKind, ConversationOperationSettlement as Settlement,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest, ConversationPromptRequest,
    EndpointRef, HarnessKind, MessageContent, MessageDelivery, OperationId, PositiveSeconds,
    ProviderIdentity, ProviderOperationEffect, ProviderRequestedPolicy, ProviderRequestedSettings,
    RouterAccess, SessionRef,
};
use serde_json::json;
use std::{os::unix::fs::DirBuilderExt as _, path::Path, sync::Arc};
use switchboard_central_link::DialAddress;
use switchboard_message_system::test_support::{EnrolledFixtureMac, KnownRecipient};
use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};
use switchboard_ticket_authority::LocalOwnerProofAuthority;
use tokio::sync::watch;

async fn enroll(fixture: &Fixture, parent: &Path) -> Arc<EnrolledFixtureMac> {
    let central = &fixture.central;
    central.activate_ticket_signing_key().await.unwrap();
    let mac = EnrolledFixtureMac::enroll_for_owner(
        parent,
        "m",
        fixture.clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, token) = central
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000da15")
                .await
                .unwrap();
            (
                enrollment.parse().unwrap(),
                switchboard_machine_enrollment::SecretValue::new(token).unwrap(),
            )
        },
        None,
    )
    .await;
    central
        .allow_session_workspace(mac.address.machine_id.as_str())
        .await
        .unwrap();
    Arc::new(mac)
}

async fn start(
    fixture: &Fixture,
    mac: &Arc<EnrolledFixtureMac>,
    tap: &WireTap,
) -> CollaborationRuntime {
    let root = mac.root();
    let central = &fixture.central;
    let link =
        DialAddress::test_loopback(&tap.dial_url(&central.url(central.organization_id.as_str())))
            .unwrap();
    let enrolled = mac.clone();
    let clock = fixture.clock.clone();
    let (tx, mut ready) = watch::channel(false);
    let system = HostMessageSystemFixture::new(move |_, _, _, events| {
        let events = events.with_ticket_readiness(tx.clone());
        let enrolled = enrolled.clone();
        let link = link.clone();
        let clock = clock.clone();
        Box::pin(async move {
            let recipient = Arc::new(KnownRecipient(enrolled.address.session_id.clone()));
            enrolled
                .start_with_events(link, clock, recipient, |_| events)
                .await
                .system
        })
    });
    let settings = codex_router_host::read_provider_settings(root).unwrap();
    let providers = settings
        .custom_startups(root)
        .into_iter()
        .filter_map(|(_, result)| result.unwrap())
        .map(|startup| match startup {
            codex_router_host::ExternalProviderStartup::Launch(binding) => {
                codex_router_host::ExternalProviderStartup::Launch(binding.with_mcp_stdio_bridge(
                    codex_router_host::McpStdioBridge {
                        executable: root.join("bridge.sock"),
                        arguments: vec!["mcp-stdio-bridge".into()],
                    },
                ))
            }
            unavailable @ codex_router_host::ExternalProviderStartup::Unavailable { .. } => {
                unavailable
            }
        })
        .collect();
    let proofs = LocalOwnerProofAuthority::new(rustix::process::geteuid().as_raw()).unwrap();
    let runtime = CollaborationRuntime::runtime_test_start_with_authenticated_message_system(
        CollaborationRuntimeInputs {
            mcp_stdio_bridge: None,
            directory: codex_router_host::router_collaboration_directory(root),
            codex_home: root.join("codex"),
            backend_socket: root.join("b.sock"),
            mcp_bind: "127.0.0.1:0".parse().unwrap(),
            native_schema: None,
            peer_registry_directory: Some(root.join("peers")),
            remote_control_server_name: None,
            owner_human_id: Some(OWNER.to_owned().try_into().unwrap()),
        },
        providers,
        MessageSystemTestStart {
            router_root: root.to_owned(),
            message_system: system,
            local_owner_proofs: proofs.verifier(),
            tailscale: None,
            session_key_custody: Some(KeychainDataKeyCustody::with_keychain(
                root.join("secrets"),
                Arc::new(EnrolledFixtureKey),
            )),
        },
        fixture.clock.clone(),
    )
    .await
    .unwrap();
    router_clock::timeout(
        fixture.clock.as_ref(),
        std::time::Duration::from_secs(30),
        ready.wait_for(|ready| *ready),
    )
    .await
    .expect("ticket feed ready before deadline")
    .unwrap();
    runtime
}

fn owner() -> ProviderIdentity {
    ProviderIdentity::Human {
        human_id: OWNER.to_owned().try_into().unwrap(),
    }
}
fn policy() -> ProviderRequestedPolicy {
    ProviderRequestedPolicy {
        access: RouterAccess::WorkspaceWrite,
    }
}

async fn settled(host: &ExternalProviderSupervisor, operation_id: OperationId) -> Settlement {
    let waited = host
        .wait(ConversationOperationWaitRequest {
            operation_id,
            timeout_seconds: PositiveSeconds::try_from(30).unwrap(),
        })
        .await
        .unwrap();
    let ConversationOperationWaitOutput::Available { settlement } = waited.output else {
        panic!("missing completion: {:?}", waited.output)
    };
    settlement
}

async fn create(runtime: &CollaborationRuntime, root: &Path, endpoint: &str) -> SessionRef {
    let host = runtime.provider_supervisor_for_test().unwrap();
    let operation_id = OperationId::generate();
    let request = ConversationCreateRequest {
        operation_id: operation_id.clone(),
        endpoint: EndpointRef {
            service_id: runtime.service_id().clone(),
            endpoint_id: endpoint.to_owned().try_into().unwrap(),
        },
        generation: None,
        working_directory: root.display().to_string().try_into().unwrap(),
        created_by: owner(),
        approver: owner(),
        requested_policy: policy(),
        settings: Some(ProviderRequestedSettings {
            mode: Some("auto".into()),
            model: Some("other".into()),
            effort: Some("high".into()),
            fast: None,
        }),
        work_roots: vec![],
        target_machine_id: None,
        full_access_approval_id: None,
    };
    if endpoint == "acp-demo-local" {
        for approval in [
            None,
            Some("019f0000-0000-7000-8000-00000000aa11".parse().unwrap()),
        ] {
            let mut unsafe_request = request.clone();
            unsafe_request.operation_id = OperationId::generate();
            unsafe_request.full_access_approval_id = approval;
            unsafe_request.settings.as_mut().unwrap().mode = Some("trust".into());
            let admitted = host
                .admit_fixture_start_for_test(
                    unsafe_request,
                    ProviderStartAuthority::Operator {
                        workspace: OperatorWorkspaceSelection::Named(
                            SESSION_WORKSPACE.parse().unwrap(),
                        ),
                    },
                )
                .unwrap();
            let Err(refusal) = host.create_admitted_for_test(admitted).await else {
                panic!("an unlisted mode was admitted during create")
            };
            let message = String::from(refusal.message);
            assert!(
                message.contains("safeModes") && message.contains("trust"),
                "{message}"
            );
            assert_eq!(refusal.effect, ProviderOperationEffect::None);
        }
    }
    let admitted = host
        .admit_fixture_start_for_test(
            request,
            ProviderStartAuthority::Operator {
                workspace: OperatorWorkspaceSelection::Named(SESSION_WORKSPACE.parse().unwrap()),
            },
        )
        .unwrap();
    host.create_admitted_for_test(admitted).await.unwrap();
    match settled(&host, operation_id).await {
        Settlement::Created { target, .. } => target,
        other => panic!("create failed {other:?}"),
    }
}

fn prompt(target: &SessionRef, text: &str, delivery: MessageDelivery) -> ConversationPromptRequest {
    ConversationPromptRequest {
        operation_id: OperationId::generate(),
        input_id: None,
        target: target.clone(),
        generation: None,
        requested_by: owner(),
        approver: owner(),
        prompt: MessageContent::HumanUser {
            text: text.to_owned().try_into().unwrap(),
        },
        delivery,
    }
}

fn configure(root: &Path) {
    let agent = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/support/custom-acp-agent.mts"
    );
    let program = node_test_fixture::node_executable().unwrap();
    write_settings(
        root,
        json!({
            "demo":{"name":"Demo agent","enabled":true,"executable":program,"arguments":[agent,root,"custom"]},
            "other":{"name":"Second agent","enabled":true,"executable":program,"arguments":[agent,root,"other"],"safeModes":["trust"],"extras":{"steer":"secondPrompt","compactCommand":"/shrink","toolSchemaPatterns":"re2"}},
            "missing":{"name":"Missing","enabled":true,"executable":root.join("missing"),"arguments":[]}
        }),
    );
}

fn write_settings(root: &Path, custom: serde_json::Value) {
    let disabled = json!({"enabled":false,"arguments":[]});
    let document = json!({"providers":{
        "version":1, "providers":{"claude":disabled,"cursor":disabled},"custom":custom
    }});
    std::fs::write(
        codex_router_host::router_settings_path(root),
        document.to_string(),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn config_only_agent_registers_answers_restores_and_closes() {
    use central_link_protocol::person_link_rpc::PersonSessionState;
    use tokio::io::AsyncWriteExt as _;
    let fixture = Fixture::start().await;
    let parent = tempfile::Builder::new()
        .prefix("ws3")
        .tempdir_in("/tmp")
        .unwrap();
    let mac = enroll(&fixture, parent.path()).await;
    let root = mac.root();
    // All three starts must find the same private identity directory.
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(codex_router_host::router_collaboration_directory(root))
        .unwrap();
    configure(root);
    let tap = WireTap::start_with_hold(&fixture.central.origin(), None).await;
    let hold = tokio::net::UnixListener::bind(root.join("held.sock")).unwrap();
    let runtime = start(&fixture, &mac, &tap).await;
    let (built_in, built_in_id, _) = fixture
        .mac_a
        .start_operator_session(
            "019f0000-0000-7000-8000-00000000da16",
            fixture.workspace_a.clone(),
            root,
        )
        .await;
    let before_create = tap.log().start_and_mode_calls();
    let target = create(&runtime, root, "acp-demo-local").await;
    // Two refused creates precede this accepted one. Only its eligibility and registration cross the link.
    assert_eq!(tap.log().start_and_mode_calls() - before_create, 2);
    let other = create(&runtime, root, "acp-other-local").await;
    assert_ne!(target.endpoint, other.endpoint);
    let mut person = fixture.signin.client();
    let sessions = person.list_sessions(None).await.unwrap();
    let session_id = String::from(target.session_id.clone());
    let registered = sessions
        .iter()
        .find(|row| row.read_address.session_id.as_str() == session_id)
        .unwrap();
    assert_eq!(
        registered.agent_program,
        AgentProgram::Custom {
            id: "demo".parse().unwrap(),
            name: "Demo agent".parse().unwrap()
        }
    );
    assert!(sessions.iter().any(|row| row.agent_program
        == AgentProgram::BuiltIn(HarnessKind::Claude)
        && row.central_session_id == built_in_id
        && row.read_address.session_id.as_str() == String::from(built_in.session_id.clone())));
    let host = runtime.provider_supervisor_for_test().unwrap();
    assert!(sessions.iter().any(|row|row.read_address.session_id.as_str()=="second-custom" &&
        matches!(&row.agent_program,AgentProgram::Custom{id,name} if id.as_str()=="other" && name.as_str()=="Second agent")));
    assert!(
        std::fs::read_to_string(root.join("other.log"))
            .unwrap()
            .contains("re2")
    );
    check_second_prompt(&fixture, &host, root, &other).await;
    let request = prompt(&target, "first", MessageDelivery::Auto);
    let first = request.operation_id.clone();
    host.prompt(request).await.unwrap();
    // The agent connects only after receiving the response to the shared Cursor request.
    let (mut gate, _) = router_clock::timeout(
        fixture.clock.as_ref(),
        std::time::Duration::from_secs(30),
        hold.accept(),
    )
    .await
    .expect("question response before deadline")
    .unwrap();
    let steering = prompt(&target, "refused", MessageDelivery::Steer);
    let operation_id = steering.operation_id.clone();
    let refusal = match host.prompt(steering).await {
        Err(failure) => failure,
        Ok(_) => match host
            .wait(ConversationOperationWaitRequest {
                operation_id,
                timeout_seconds: PositiveSeconds::try_from(30).unwrap(),
            })
            .await
        {
            Err(failure) => failure,
            Ok(_) => panic!("an unsupported steer settled successfully"),
        },
    };
    assert_eq!(
        refusal.kind,
        ConversationOperationFailureKind::UnsupportedCapability
    );
    assert_eq!(refusal.effect, ProviderOperationEffect::None);
    let message = String::from(refusal.message);
    assert!(
        message.contains("steer") && message.contains("queue") && message.contains("cancel"),
        "{message}"
    );
    gate.write_all(b"end").await.unwrap();
    assert!(
        matches!(settled(&host,first).await,Settlement::PromptCompleted{response:Some(text),..} if text.as_str()=="answer")
    );
    let before_settings = tap.log().start_and_mode_calls();
    for approval in [
        None,
        Some("019f0000-0000-7000-8000-00000000aa11".parse().unwrap()),
    ] {
        let Err(refused) = host
            .settings_set(collaboration_protocol::ProviderSettingsSetRequest {
                target: target.clone(),
                actor: ProviderIdentity::Session(target.clone()),
                setting: collaboration_protocol::ProviderSettingName::Mode,
                value: "trust".into(),
                full_access_approval_id: approval,
            })
            .await
        else {
            panic!("unlisted mode allowed from a session")
        };
        assert!(refused.message.contains("trust") && refused.message.contains("safeModes"));
    }
    for mode in ["auto", "trust"] {
        host.settings_set_with_transport(
            collaboration_protocol::ProviderSettingsSetRequest {
                target: target.clone(),
                actor: owner(),
                setting: collaboration_protocol::ProviderSettingName::Mode,
                value: mode.into(),
                full_access_approval_id: None,
            },
            collaboration_contracts::SettingsTransportAuthority::OwnerSocket,
        )
        .await
        .unwrap();
    }
    assert_eq!(tap.log().start_and_mode_calls(), before_settings);
    drop(host);
    runtime.shutdown().await.unwrap();
    let receipt = root.join("custom.log");
    let before = std::fs::read_to_string(&receipt).unwrap();
    eprintln!("registered {session_id}, extension response {before}");
    assert!(before.contains(&format!("question {session_id} -32601")));
    assert!(before.contains("tools/call endpoints_list ok"));
    assert_eq!(before.matches("session/prompt").count(), 1);
    assert_eq!(before.matches("session/new").count(), 1);
    assert!(!before.contains("steering"));
    assert_eq!(before.matches("session/set_mode").count(), 1);
    assert!(before.contains("set-mode trust"));
    write_settings(
        root,
        json!({"other":{"name":"Other","enabled":true,"executable":root.join("missing"),"arguments":[]}}),
    );
    let removed = start(&fixture, &mac, &tap).await;
    let host = removed.provider_supervisor_for_test().unwrap();
    let directory = || {
        collaboration_protocol::ProviderWorkingDirectory::try_from(root.display().to_string())
            .unwrap()
    };
    for answer in [
        host.prompt(prompt(&target, "removed", MessageDelivery::Auto))
            .await,
        host.load(ConversationLoadRequest {
            operation_id: OperationId::generate(),
            target: target.clone(),
            generation: None,
            working_directory: directory(),
            requested_by: owner(),
            approver: owner(),
            requested_policy: policy(),
        })
        .await,
        host.resume(collaboration_protocol::ConversationResumeRequest {
            operation_id: OperationId::generate(),
            target: target.clone(),
            generation: None,
            working_directory: directory(),
            requested_by: owner(),
            approver: owner(),
            requested_policy: policy(),
        })
        .await,
    ] {
        let Err(error) = answer else {
            panic!("removed custom agent accepted work")
        };
        assert_eq!(error.effect, ProviderOperationEffect::None);
        assert_eq!(
            String::from(error.message),
            "no custom agent with this id is running on this Mac; `codex-router doctor` lists the configured agents and why one is not running"
        );
    }
    drop(host);
    removed.shutdown().await.unwrap();
    configure(root);
    let runtime = start(&fixture, &mac, &tap).await;
    let host = runtime.provider_supervisor_for_test().unwrap();
    let load = OperationId::generate();
    host.load(ConversationLoadRequest {
        operation_id: load.clone(),
        target: target.clone(),
        generation: None,
        working_directory: root.display().to_string().try_into().unwrap(),
        requested_by: owner(),
        approver: owner(),
        requested_policy: policy(),
    })
    .await
    .unwrap();
    assert!(matches!(
        settled(&host, load).await,
        Settlement::Loaded { .. }
    ));
    let after = std::fs::read_to_string(&receipt).unwrap();
    let second = after.strip_prefix(&before).unwrap();
    assert!(
        second.contains("start default low")
            && second.contains("session/load")
            && second.contains("model other")
            && second.contains("thought_level high"),
        "{second}"
    );
    assert_eq!(
        second.matches("session/set_mode").count(),
        0,
        "unlisted mode must not be restored"
    );
    let close = OperationId::generate();
    host.close(ConversationCloseRequest {
        operation_id: close.clone(),
        target: target.clone(),
        generation: None,
        requested_by: owner(),
        approver: owner(),
    })
    .await
    .unwrap();
    assert!(matches!(
        settled(&host, close).await,
        Settlement::Closed { .. }
    ));
    let closed = std::fs::read_to_string(&receipt).unwrap();
    assert_eq!(
        closed
            .strip_prefix(&after)
            .unwrap()
            .matches("session/close")
            .count(),
        1,
        "a close must reach the agent once"
    );
    // A closed session can be loaded again, so Central keeps it.
    assert!(
        person
            .list_sessions(None)
            .await
            .unwrap()
            .iter()
            .any(
                |row| row.central_session_id == registered.central_session_id
                    && row.session_state == PersonSessionState::Active
            )
    );
    drop(person);
    drop(host);
    runtime.shutdown().await.unwrap();
    fixture.close().await;
}

async fn check_second_prompt(
    fixture: &Fixture,
    host: &ExternalProviderSupervisor,
    root: &Path,
    other: &SessionRef,
) {
    use tokio::io::AsyncWriteExt as _;
    let hold = tokio::net::UnixListener::bind(root.join("steer.sock")).unwrap();
    let bridge = tokio::net::UnixListener::bind(root.join("bridge.sock")).unwrap();
    let first = prompt(other, "first turn", MessageDelivery::Auto);
    let original = first.operation_id.clone();
    host.prompt(first).await.unwrap();
    router_clock::timeout(
        fixture.clock.as_ref(),
        std::time::Duration::from_secs(30),
        serve_stdio(bridge, fixture, root),
    )
    .await
    .expect("bridge request");
    let (mut gate, _) = router_clock::timeout(
        fixture.clock.as_ref(),
        std::time::Duration::from_secs(30),
        hold.accept(),
    )
    .await
    .expect("first turn open")
    .unwrap();
    let steer = prompt(other, "join", MessageDelivery::Steer);
    let operation = steer.operation_id.clone();
    host.prompt(steer).await.unwrap();
    assert!(
        matches!(settled(host,operation).await,Settlement::Steered{target,..} if target==*other)
    );
    gate.write_all(b"finish").await.unwrap();
    assert!(
        matches!(settled(host,original).await,Settlement::PromptCompleted{response:Some(answer),..} if answer.as_str()=="joined")
    );
    let wire = std::fs::read_to_string(root.join("other.log")).unwrap();
    assert!(wire.contains("bridge endpoints_list ok"));
    assert!(wire.contains("second prompt"));
    assert_eq!(wire.matches("session/prompt").count(), 2);
}

// Exercise the bridge on the agent's stream with the injected arguments. Process spawning
// belongs to the CLI journey. The socket carries the two stdio streams here.
async fn serve_stdio(listener: tokio::net::UnixListener, fixture: &Fixture, root: &Path) {
    use collaboration_client::mcp_stdio_bridge::{
        RouterMcpEndpointUrl, ToolSchemaPatterns, load_bearer_token_file,
        run_mcp_stdio_bridge_with_bearer_token,
    };
    use tokio::io::{AsyncBufReadExt as _, BufReader};
    let (stream, _) = listener.accept().await.unwrap();
    let (input, output) = stream.into_split();
    let mut input = BufReader::new(input);
    let mut line = String::new();
    input.read_line(&mut line).await.unwrap();
    let args: Vec<String> = serde_json::from_str(&line).unwrap();
    let [command, re2, url_flag, url, bearer_flag, file] = args.as_slice() else {
        panic!("missing bridge arguments")
    };
    assert_eq!(command, "mcp-stdio-bridge");
    assert_eq!(re2, "--re2-schema-patterns");
    assert_eq!(url_flag, "--url");
    assert_eq!(bearer_flag, "--bearer-token-file");
    let file = Path::new(file);
    assert!(
        file.starts_with(
            codex_router_host::router_collaboration_directory(root).join("mcp-tokens")
        )
    );
    let token = load_bearer_token_file(file).unwrap();
    let endpoint = RouterMcpEndpointUrl::parse(url).unwrap();
    run_mcp_stdio_bridge_with_bearer_token(
        endpoint,
        ToolSchemaPatterns::Re2,
        Some(token),
        fixture.clock.clone(),
        input,
        output,
    )
    .await
    .unwrap();
}
