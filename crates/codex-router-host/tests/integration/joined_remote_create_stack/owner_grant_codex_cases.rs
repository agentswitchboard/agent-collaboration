//! A signed-in owner starts Codex on a connected Host. The native WebSocket peer
//! is scripted. The grant, launch adapter and registration are real.
use super::{
    fixture::{EnrolledFixtureKey, TwoMacRemoteCreateStack, WireTap},
    fixture_central_rows::central_rows,
    parent_approval_support::{parent_proof, text},
};
use central_link_protocol::{
    SessionRequestProof,
    session_create_rpc::{
        CreateRemoteSessionRefusal as Refusal, CreateRemoteSessionReply as Reply,
        CreateRemoteSessionRequest, CreateSessionRpc, ExecuteCreateSessionReply,
        RemoteCreateCreator,
    },
};
use central_storage::SqlValue;
use codex_native_integration::{NativeSchemaExport, executable_identity};
use codex_router_host::{
    BackendSchemaEvidence, CollaborationRuntime, CollaborationRuntimeInputs,
    HostMessageSystemFixture, MessageSystemTestStart,
};
use codex_router_secret_store::data_key_custody::KeychainDataKeyCustody;
use collaboration_central_conformance::signin_fixtures::OWNER;
use collaboration_protocol::{EndpointRef, OperationId};
use fleet_identity_protocol::HarnessKind;
use futures_util::{SinkExt as _, StreamExt as _};
use router_clock::RuntimeClock as _;
use serde_json::{Value, json};
use std::{
    os::unix::fs::{DirBuilderExt as _, PermissionsExt as _},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use switchboard_central_link::DialAddress;
use switchboard_message_system::{
    CentralWorkOutcome,
    test_support::{EPOCH, EnrolledFixtureMac},
};
use switchboard_session_registration::{
    ProviderSessionRegistration, RemoteCreateRuntimeTarget, remote_create_executor,
};
use switchboard_ticket_authority::LocalOwnerProofAuthority;
use tokio::net::UnixListener;
use tokio_tungstenite::tungstenite::Message;
use workspace_ids::MachineId;

const CHAT: &str = "019f0000-0000-7000-8000-000000006d01";
const MODEL: &str = "gpt-5.6-sol";

fn owner_request(
    stack: &TwoMacRemoteCreateStack,
    machine: &MachineId,
    work: &Path,
) -> CreateRemoteSessionRequest {
    CreateRemoteSessionRequest {
        agent_program: HarnessKind::Codex,
        model: Some(MODEL.into()),
        effort: Some("medium".into()),
        ..TwoMacRemoteCreateStack::owner_request(
            OperationId::generate().as_str(),
            machine.clone(),
            Some(stack.workspace_a.clone()),
            work,
            "auto",
            false,
        )
    }
}

async fn native_schema(root: &Path) -> Arc<NativeSchemaExport> {
    let mut methods = serde_json::Map::new();
    for name in [
        "ThreadRead",
        "ThreadResume",
        "ThreadStart",
        "ThreadLoadedList",
        "TurnStart",
        "TurnSteer",
        "TurnInterrupt",
    ] {
        for suffix in ["Params", "Response"] {
            methods.insert(format!("{name}{suffix}"), json!({"type":"object"}));
        }
    }
    let schema = json!({"definitions":{
        "v2":methods,
        "ServerRequest":{"type":"object","required":["id","method","params"]},
        "ServerNotification":{"type":"object","required":["method","params"]}
    }});
    let generator = root.join("native-schema.ts");
    let node = node_test_fixture::node_executable().unwrap();
    std::fs::write(&generator, format!(
        "#!{}\nimport {{ writeFileSync }} from 'node:fs';\nwriteFileSync(process.argv[6] + '/codex_app_server_protocol.schemas.json', JSON.stringify({schema}));\n",
        node.display(),
    )).unwrap();
    std::fs::set_permissions(&generator, std::fs::Permissions::from_mode(0o700)).unwrap();
    let identity = executable_identity(&generator).await.unwrap();
    Arc::new(
        NativeSchemaExport::generate(&identity, &root.join("schema"))
            .await
            .unwrap(),
    )
}

async fn native_peer(listener: UnixListener, work: &Path, starts: Arc<AtomicUsize>) {
    let work = work.canonicalize().unwrap();
    let mut peers = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            Some(result) = peers.join_next(), if !peers.is_empty() => result.unwrap(),
            accepted = listener.accept() => {
                let (stream, _) = accepted.unwrap();
                let starts = starts.clone();
                let work = work.clone();
                peers.spawn(async move {
                    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                    while let Some(Ok(Message::Text(frame))) = socket.next().await {
                        let request: Value = serde_json::from_str(&frame).unwrap();
                        let Some(id) = request.get("id") else { continue };
                        let result = match request["method"].as_str() {
                            Some("initialize") => json!({}),
                            Some("thread/loaded/list") => json!({"data":[]}),
                            Some("thread/start") => {
                                assert_eq!(starts.fetch_add(1, Ordering::SeqCst), 0, "second native launch");
                                let params = &request["params"];
                                assert_eq!(params["model"], MODEL);
                                assert_eq!(params["config"]["model_reasoning_effort"], "medium");
                                assert_eq!(params["cwd"], json!(work));
                                assert_eq!(params["permissions"], "router-workspace-write");
                                assert!(params.get("runtimeWorkspaceRoots").is_none());
                                json!({"thread":{"id":CHAT,"cwd":work,"status":{"type":"idle"},
                                    "turns":[],"createdAt":1,"model":MODEL,"reasoningEffort":"medium"},
                                    "cwd":work,"model":MODEL,"reasoningEffort":"medium"})
                            }
                            other => panic!("unexpected Codex request {other:?}"),
                        };
                        socket.send(Message::Text(json!({"id":id,"result":result}).to_string().into())).await.unwrap();
                    }
                });
            }
        }
    }
}

// The two existing Macs serve external providers only. Enroll a Codex-only Host
// on the same Central so a missing native adapter cannot satisfy a refusal test.
async fn codex_host(
    stack: &TwoMacRemoteCreateStack,
    root: &Path,
    wire: &WireTap,
) -> (CollaborationRuntime, MachineId) {
    let central = &stack.central;
    let enrolled = Arc::new(
        EnrolledFixtureMac::enroll(
            root,
            "codex",
            stack.clock.clone(),
            central.organization_id.as_str().parse().unwrap(),
            |machine| async move {
                let (id, secret) = central
                    .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-000000006d02")
                    .await
                    .unwrap();
                (
                    id.parse().unwrap(),
                    switchboard_machine_enrollment::SecretValue::new(secret).unwrap(),
                )
            },
        )
        .await,
    );
    let machine = enrolled.address.machine_id.clone();
    central
        .allow_session_workspace(machine.as_str())
        .await
        .unwrap();
    let router_root = enrolled.root().to_owned();
    let link =
        DialAddress::test_loopback(&wire.dial_url(&central.url(central.organization_id.as_str())))
            .unwrap();
    let message_system = HostMessageSystemFixture::new(move |_, clock, recipients, events| {
        let enrolled = enrolled.clone();
        let link = link.clone();
        Box::pin(async move {
            enrolled
                .start_with_events(link, clock, recipients, |_| events)
                .await
                .system
        })
    });
    let export = native_schema(root).await;
    let directory = root.join("c");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .unwrap();
    let proofs = LocalOwnerProofAuthority::new(rustix::process::geteuid().as_raw()).unwrap();
    let mut host = CollaborationRuntime::runtime_test_start_with_authenticated_message_system(
        CollaborationRuntimeInputs {
            directory,
            codex_home: router_root.join("codex"),
            backend_socket: root.join("b.sock"),
            mcp_bind: ([127, 0, 0, 1], 0).into(),
            native_schema: Some(export.clone()),
            peer_registry_directory: Some(router_root.join("peers")),
            remote_control_server_name: None,
            owner_human_id: None,
            mcp_stdio_bridge: None,
        },
        vec![],
        MessageSystemTestStart {
            session_key_custody: Some(KeychainDataKeyCustody::with_keychain(
                router_root.join("secrets"),
                Arc::new(EnrolledFixtureKey),
            )),
            router_root,
            message_system,
            local_owner_proofs: proofs.verifier(),
            tailscale: None,
        },
        stack.clock.clone(),
    )
    .await
    .unwrap();
    host.backend_ready(
        EPOCH.to_owned().try_into().unwrap(),
        Some(BackendSchemaEvidence {
            running_executable: export.executable(),
            export: &export,
        }),
    )
    .await
    .unwrap();
    (host, machine)
}

async fn refuse_remote_delegate(
    stack: &TwoMacRemoteCreateStack,
    wire: &WireTap,
    mut request: CreateRemoteSessionRequest,
) {
    let mac = &stack.mac_a;
    let (parent, _, _) = mac
        .start_operator_session(
            "019f0000-0000-7000-8000-000000006d03",
            stack.workspace_a.clone(),
            mac.root.path(),
        )
        .await;
    let proof = parent_proof(stack, &parent).await;
    let operation = request.operation_id.clone();
    let parent_id = proof.central_session_id.clone();
    request.delegate = true;
    request.caller_session = Some(SessionRequestProof {
        central_session_id: proof.central_session_id,
        secret: proof.secret,
    });
    let calls = mac.mac.system.central_calls();
    let link = calls.registered_link().unwrap();
    let reply = calls
        .call_on::<CreateSessionRpc>(
            &link,
            proof.organization_id,
            request,
            stack.clock.monotonic_now().after(Duration::from_secs(5)),
        )
        .await;
    let CentralWorkOutcome::Answered(reply) = reply else {
        panic!("delegate request did not reach Central");
    };
    let (_, execution) = wire
        .log()
        .create_request(&operation)
        .expect("target received delegate grant");
    assert_eq!(
        execution.creator,
        RemoteCreateCreator::ParentSession {
            parent_central_session_id: parent_id,
        }
    );
    assert_eq!(
        reply,
        Reply::Refused {
            reason: Refusal::CreatorNotAllowed {}
        }
    );
}

#[tokio::test]
async fn person_grant_creates_one_ordinary_codex_session_and_rejects_unsafe_starts() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let root = tempfile::Builder::new()
        .prefix("cr")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let work = root.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let wire = WireTap::start_with_hold(&stack.central.origin(), None).await;
    let listener = UnixListener::bind(root.path().join("b.sock")).unwrap();
    let starts = Arc::new(AtomicUsize::new(0));
    let journey = async {
        let (host, machine) = codex_host(&stack, root.path(), &wire).await;
        let new_request = || owner_request(&stack, &machine, &work);
        let request = new_request();
        let reply = stack.owner_create(request.clone()).await;
        let Reply::Created {
            target,
            central_session_id,
            provider_endpoint,
        } = reply
        else {
            panic!("owner grant failed: {reply:?}");
        };
        assert_eq!(target.machine_id, machine);
        assert_eq!(target.session_id.as_str(), CHAT);
        assert_eq!(provider_endpoint.endpoint_id, "codex-local");
        assert_eq!(
            provider_endpoint.service_id,
            String::from(host.service_id().clone())
        );
        let (_, execution) = wire.log().create_request(&request.operation_id).unwrap();
        assert!(
            matches!(execution.creator, RemoteCreateCreator::Person { person_id } if person_id.as_str() == OWNER)
        );
        let replay = stack.owner_create(request).await;
        assert!(
            matches!(
                replay,
                Reply::Refused {
                    reason: Refusal::ExecutionFailed { .. }
                }
            ),
            "{replay:?}"
        );
        for mode in ["bypassPermissions", "yolo"] {
            let mut invalid = new_request();
            invalid.mode = mode.into();
            assert_eq!(
                stack.owner_create(invalid).await,
                Reply::Refused {
                    reason: Refusal::FullAccessForbidden {}
                }
            );
        }
        let mut invalid = [(); 7].map(|()| new_request());
        invalid[0].model = None;
        invalid[1].effort = None;
        invalid[2].model = Some("bad model".into());
        invalid[3].effort = Some(" medium".into());
        invalid[4].mode = "plan".into();
        invalid[5]
            .work_roots
            .push(work.to_string_lossy().into_owned());
        invalid[6].fast = Some("on".into());
        for request in invalid {
            let reply = stack.owner_create(request).await;
            assert!(
                matches!(
                    reply,
                    Reply::Refused {
                        reason: Refusal::ExecutionFailed { .. }
                    }
                ),
                "{reply:?}"
            );
        }
        refuse_remote_delegate(&stack, &wire, new_request()).await;
        let rows = central_rows(&stack,
            "SELECT s.central_session_id, s.current_agent_session_id, s.agent_program, s.session_kind, d.parent_session_id \
             FROM actor_machine_sessions s LEFT JOIN actor_delegates d ON d.delegate_session_id=s.central_session_id \
             WHERE s.current_machine_id=?",
            machine.as_str()).await;
        assert_eq!(
            rows,
            vec![vec![
                text(central_session_id.as_str()),
                text(CHAT),
                text("codex"),
                text("ordinary"),
                SqlValue::Null
            ]]
        );
        host.shutdown().await.unwrap();
    };
    tokio::select! {
        () = native_peer(listener, &work, starts.clone()) => panic!("native peer stopped"),
        () = journey => {}
    }
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    stack.close().await;
}

#[tokio::test]
async fn a_live_owner_grant_cannot_move_to_another_machine_enrollment_or_organization() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac = &stack.mac_b;
    let hold = &mac.kinds.create_hold;
    hold.close();
    let request = owner_request(&stack, &mac.machine_id, mac.root.path());
    let id = request.operation_id.clone();
    {
        let original = stack.owner_create(request);
        tokio::pin!(original);
        tokio::select! {
            () = hold.until_arrived(1) => {}
            reply = &mut original => panic!("owner call finished before the hold: {reply:?}"),
        }
        let (target, execution) = mac.wire.log().create_request(&id).unwrap();
        let registrar = ProviderSessionRegistration::new(
            mac.mac.system.central_calls(),
            mac.custody.clone(),
            mac.store.clone(),
            mac.credentials.clone(),
            mac.clock.clone(),
            None,
        );
        let endpoint = EndpointRef {
            service_id: mac.endpoint.service_id.clone(),
            endpoint_id: "codex-local".to_owned().try_into().unwrap(),
        };
        let executor = remote_create_executor(
            Arc::new(move |program| {
                assert_eq!(program, HarnessKind::Codex);
                Some(RemoteCreateRuntimeTarget {
                    registrar: registrar.clone(),
                    endpoint: endpoint.clone(),
                })
            }),
            Arc::new(|_| panic!("mismatched target reached launch")),
        );
        let mut wrong = [(); 3].map(|()| target.clone());
        wrong[0].machine_id = stack.mac_a.machine_id.clone();
        wrong[1].enrollment_id = "019f0000-0000-7000-8000-000000006d04"
            .to_owned()
            .try_into()
            .unwrap();
        wrong[2].organization_id = "019f0000-0000-7000-8000-000000006d05"
            .to_owned()
            .try_into()
            .unwrap();
        for target in wrong {
            assert_eq!(
                executor
                    .execute_create_session(target, execution.clone())
                    .await,
                ExecuteCreateSessionReply::Refused {
                    reason: Refusal::CallerMismatch {}
                }
            );
        }
        // The wire rejects blank settings. The executor must also reject
        // them when it receives a typed request directly.
        let mut blank = [(); 2].map(|()| execution.clone());
        blank[0].model = Some(" ".into());
        blank[1].effort = Some(" ".into());
        for request in blank {
            assert!(matches!(
                executor
                    .execute_create_session(target.clone(), request)
                    .await,
                ExecuteCreateSessionReply::Refused {
                    reason: Refusal::ExecutionFailed { .. }
                }
            ));
        }
        hold.release();
        assert_eq!(
            original.await,
            Reply::Refused {
                reason: Refusal::UnsupportedProgram {}
            }
        );
    }
    stack.close().await;
}
