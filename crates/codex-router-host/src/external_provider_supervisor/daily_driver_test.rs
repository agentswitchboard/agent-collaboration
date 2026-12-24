//! Exercise a ticketed command over the Host, a managed ACP peer and enrolled Tokio Central.
use super::{
    authenticated_create_intake_fixture::claude_binding, tests::fixture_session_key_custody,
};

use crate::{
    ExternalProviderRuntime, ExternalProviderSupervisor, LiveSessionOwnership,
    LiveSessionOwnershipCheck, session_command_adapter::HostSessionCommandAdapter,
};
use acp_client_runtime::{McpHttpServer, ProviderModelPicker};
use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_tokio::test_support::start_session_link_fixture;
use collaboration_contracts::DeliveryFuture;
use collaboration_protocol::{
    ConversationCreateRequest, ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, OperationId, ProviderIdentity, ProviderRequestedPolicy,
    ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess, SessionRef,
};
use collaboration_service::SessionMcpTokenRegistry;
use router_clock::ManualClock;
use serde_json::json;
use std::sync::Arc;
use switchboard_message_system::test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient};
use switchboard_session_calls::{
    CommandAction as Action, CommandEnding as Ending, CommandRefusalCode as Reason, CommandRequest,
    CommandResponse, PromptPart, PromptSettings, ReadContractVersion,
};
use switchboard_session_command_service::{
    CommandLimits, CommandServiceParts, NoCommandSteps, SessionCommandService, turn_end_channel,
};
use switchboard_session_events::SessionLogWriter;
use switchboard_session_ports::{
    SessionCommandPort, TicketAuthorityFloors,
    test_support::{drive_grant, fixture_feed_epoch, workspace_ticket_reader},
};
use switchboard_session_read_service::{ReadSessionDirectory, RevocationGate};
use switchboard_session_registration::{
    LiveSessions, OperatorWorkspaceSelection, ProviderStartAuthority, StoredSessionReadDirectory,
};
use switchboard_session_store::{ProviderOperationStore, SharedSessionStore};
use switchboard_session_store_contracts::ProviderRegistrationState;
use tokio::sync::Mutex;

struct NoPeer;
impl LiveSessions for NoPeer {
    fn is_running(&self, _: &SessionRef) -> bool {
        false
    }
}
impl LiveSessionOwnershipCheck for NoPeer {
    fn check<'a>(&'a self, _: &'a SessionRef) -> DeliveryFuture<'a, LiveSessionOwnership> {
        Box::pin(async { Ok(LiveSessionOwnership::NotLive) })
    }
}

#[derive(Clone, Copy)]
enum Scenario {
    Fork,
    Archive,
    RefuseClose,
    Side,
}
#[path = "daily_driver_fixture.rs"]
mod daily_driver_fixture;
use daily_driver_fixture::{reattach_at_seven, script};
#[tokio::test]
async fn refused_close_is_not_reported_as_closed() {
    Box::pin(run(Scenario::RefuseClose)).await
}
#[tokio::test]
async fn whole_fork_registers_once_and_the_child_takes_a_prompt() {
    Box::pin(run(Scenario::Fork)).await
}
#[tokio::test]
async fn close_then_archive_preserves_read_only_history() {
    Box::pin(run(Scenario::Archive)).await
}
#[tokio::test]
async fn private_turn_uses_no_router_credentials_or_registration() {
    Box::pin(run(Scenario::Side)).await
}

async fn run(scenario: Scenario) {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
    let central = start_session_link_fixture(clock.clone())
        .await
        .expect("central fixture");
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "daily-commands",
        clock.clone(),
        central.organization_id.as_str().parse().expect("org id"),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf99")
                .await
                .expect("grant machine");
            (
                enrollment.parse().expect("enrollment id"),
                switchboard_machine_enrollment::SecretValue::new(token).expect("secret"),
            )
        },
    )
    .await;
    central
        .allow_session_workspace(enrolled.address.machine_id.as_str())
        .await
        .expect("allow session workspace");
    let dial = switchboard_central_link::DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .expect("loopback dial address");
    let mac = enrolled
        .start(
            dial,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;

    let host_root = tempfile::tempdir().expect("host root");
    let capture_path = host_root.path().join("acp-capture.jsonl");
    let binding = claude_binding(
        "019c0000-0000-7000-8000-00000000a001",
        "019c0000-0000-7000-8000-00000000a002",
    );
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&host_root.path().join("provider.sqlite"))
            .await
            .expect("provider store"),
    ));
    let writer = SessionLogWriter::open_running_for_test(
        &host_root.path().join("history.sqlite"),
        clock.clone(),
    )
    .await
    .unwrap();
    let hub = Arc::new(
        switchboard_session_events::ProviderSessionEventHub::new(
            clock.clone(),
            crate::provider_test_support::registration_scope(store.clone()),
        )
        .with_session_log(writer.clone()),
    );
    let tcp_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind tcp");
    let tcp_addr = tcp_listener.local_addr().expect("tcp addr");
    let mcp_session_url = format!("http://{tcp_addr}/mcp/session");
    let hub_endpoint = serde_json::to_value(&binding.endpoint)
        .and_then(serde_json::from_value)
        .expect("hub endpoint");
    let runtime = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
        script(&capture_path, scenario),
        ProviderModelPicker::Standard,
        vec![McpHttpServer::new(
            "router-session",
            mcp_session_url.clone(),
        )],
        hub.clone(),
        hub_endpoint,
        Arc::new(acp_provider_adapters::ClaudeAcpBehavior::new(
            acp_provider_adapters::ClaudeSkillSource::Annotated,
        )),
        clock.clone(),
    )
    .await
    .expect("initialize provider");
    let mcp_tokens = Arc::new(SessionMcpTokenRegistry::new());
    let supervisor = Arc::new(
        ExternalProviderSupervisor::new_with_mcp_tokens(
            vec![runtime.into_binding(binding.clone())],
            store.clone(),
            Some(hub.clone()),
            None,
            clock.clone(),
            mcp_tokens.clone(),
        )
        .expect("supervisor"),
    );
    let custody = fixture_session_key_custody(enrolled.root());
    let credentials = Arc::new(tokio::sync::Mutex::new(
        switchboard_credentials_store::CredentialsStore::open_in_directory(host_root.path())
            .await
            .expect("credentials store"),
    ));
    supervisor.require_central_start_authority(
        store.clone(),
        mac.system.central_calls(),
        custody.clone(),
        credentials.clone(),
        host_root.path(),
    );
    supervisor
        .start_central_registration_reconciliation(mac.system.status())
        .await;

    // Step 1: Bootstrap one registered live Parent session via Operator admission.
    let operator: ProviderIdentity =
        serde_json::from_value(json!({ "humanId": "bootstrap-operator" })).expect("operator");
    let parent_op =
        OperationId::try_from("019c0000-0000-7000-8000-00000000b001".to_owned()).expect("op");
    std::fs::create_dir(host_root.path().join("additional")).unwrap();
    let parent_req = ConversationCreateRequest {
        operation_id: parent_op.clone(),
        endpoint: binding.endpoint.clone(),
        generation: None,
        working_directory: ProviderWorkingDirectory::try_from(
            host_root.path().display().to_string(),
        )
        .expect("cwd"),
        created_by: operator.clone(),
        approver: operator.clone(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        settings: Some(ProviderRequestedSettings {
            mode: Some("plan".to_owned()),
            ..Default::default()
        }),
        work_roots: vec![
            host_root
                .path()
                .join("additional")
                .display()
                .to_string()
                .try_into()
                .unwrap(),
        ],

        target_machine_id: None,
        full_access_approval_id: None,
    };
    let workspace_id: collaboration_protocol::WorkspaceId =
        SESSION_WORKSPACE.parse().expect("workspace id");
    let admitted_parent = supervisor
        .services
        .central_start_admission
        .get()
        .expect("registrar")
        .admit_fixture_start(
            parent_req,
            ProviderStartAuthority::Operator {
                workspace: OperatorWorkspaceSelection::Named(workspace_id.clone()),
            },
        )
        .unwrap_or_else(|error| panic!("admit parent: {}", error.message()));
    supervisor
        .create_admitted(admitted_parent)
        .await
        .expect("create parent");
    let parent_wait = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: parent_op,
            timeout_seconds: 15.try_into().expect("timeout"),
        })
        .await
        .expect("wait parent");
    let parent_session = match parent_wait.output {
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Created { target, .. },
        } => target,
        other => panic!("expected parent Created settlement, got {other:?}"),
    };
    let parent_central_id = match store
        .lock()
        .await
        .provider_registration_state(&parent_session)
        .await
        .expect("parent state")
    {
        Some(ProviderRegistrationState::Registered { binding, .. }) => binding.central_session_id,
        other => panic!("expected registered parent, got {other:?}"),
    };

    let directory = Arc::new(StoredSessionReadDirectory::new(
        store.clone(),
        credentials.clone(),
        Arc::new(NoPeer),
    ));
    let session_id: workspace_ids::SessionId = "main-session".parse().unwrap();
    let key = directory
        .locate(&session_id)
        .await
        .expect("live entry")
        .log_key;
    writer
        .ensure_session(&switchboard_session_log::SessionLogSessionInput {
            session_key: key.clone(),
            agent_kind: None,
            agent_session_id: Some("main-session".into()),
        })
        .await
        .unwrap();
    writer
        .bind_registration(&key, &parent_central_id, Some(&workspace_id))
        .await
        .unwrap();
    let person: workspace_ids::PersonId = "019abcde-f001-7a23-8b45-6789abcdef20".parse().unwrap();
    let shared = Arc::new(SharedSessionStore::new(store.clone()));
    let adapter = Arc::new(HostSessionCommandAdapter {
        owner_person: Some(person.clone()),
        local_owner: operator,
        hub: Arc::new(collaboration_service::JoinedSessionEventHub::new(
            hub,
            shared.clone(),
        )),
        supervisor: supervisor.clone(),
        store: shared,
        restore_store: store.clone(),
        ownership: Arc::new(NoPeer),
        turn_ends: turn_end_channel().0,
    });
    let gate = Arc::new(RevocationGate::new(clock.clone()));
    gate.authority_ready(fixture_feed_epoch());
    let principal = |id| {
        workspace_ticket_reader(
            id,
            TicketAuthorityFloors {
                organization_revision: 1,
                person_revision: 1,
            },
            vec![drive_grant(workspace_id.clone(), 1, 1)],
        )
        .unwrap()
    };
    let driver = principal(person);
    let machine_id = enrolled.address.machine_id.clone();
    let service = SessionCommandService::new(CommandServiceParts {
        writer: writer.clone(),
        directory: directory.clone(),
        gate,
        agent: adapter.clone(),
        central: adapter,
        clock: clock.clone(),
        machine_id: machine_id.clone(),
        router_run_id: "019abcde-f001-7a23-8b45-6789abcdef22".parse().unwrap(),
        limits: CommandLimits::default(),
        steps: Arc::new(NoCommandSteps),
    });
    let generation = if matches!(scenario, Scenario::Archive) {
        reattach_at_seven(&central, &credentials, &parent_central_id).await;
        workspace_ids::AttachmentGeneration::try_from(7_u64).unwrap()
    } else {
        workspace_ids::AttachmentGeneration::INITIAL
    };
    let command = |action| CommandRequest {
        address: workspace_ids::SessionReadAddress {
            machine_id: machine_id.clone(),
            session_id: session_id.clone(),
            attachment_generation: generation,
        },
        read_version: ReadContractVersion::FIRST,
        request_id: writer.mint_event_id().as_str().parse().unwrap(),
        expires_at_ms: u64::MAX,
        sender_sequence: None,
        display_alias: None,
        action,
    };
    let send = async |request| match service.submit_command(&driver, request).await {
        CommandResponse::Answered { ending, .. } => ending,
        other => panic!("{other:?}"),
    };
    let frames = || {
        std::fs::read_to_string(&capture_path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>()
    };
    match scenario {
        Scenario::Fork => {
            let request = command(Action::ForkSession { cut_item_id: None });
            let outsider = principal("019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap());
            assert!(matches!(
                service
                    .submit_command(&outsider, command(request.action.clone()))
                    .await,
                CommandResponse::Answered {
                    ending: Ending::Refused {
                        reason: Reason::ForkUnsupported,
                        ..
                    },
                    ..
                }
            ));
            assert!(matches!(
                send(command(Action::ForkSession {
                    cut_item_id: Some("item".parse().unwrap())
                }))
                .await,
                Ending::Refused {
                    reason: Reason::ForkUnsupported,
                    ..
                }
            ));
            assert_eq!(frames().len(), 1);
            // A full-access parent must never confer that authority on a new session.
            store
                .lock()
                .await
                .record_session_mode(&parent_session, "bypassPermissions", 42)
                .await
                .unwrap();
            let answer = send(request.clone()).await;
            assert_eq!(send(request).await, answer);
            let Ending::Forked { child, .. } = answer else {
                panic!("fork {answer:?}")
            };
            let entry = directory
                .locate(&child.session_id)
                .await
                .expect("registered child");
            assert_eq!(entry.log_key.hub_session().unwrap().2, "child-session");
            assert_eq!(
                writer
                    .head(&entry.log_key)
                    .await
                    .unwrap()
                    .unwrap()
                    .central_session_id,
                Some(child.central_session_id)
            );
            let child_record = directory
                .saved_session(&child.session_id)
                .await
                .expect("child record");
            assert_eq!(child_record.resume.requested_mode.as_deref(), Some("auto"));
            assert_eq!(
                child_record.requested_policy.access,
                RouterAccess::WriteRestricted
            );
            let wire = frames();
            assert_eq!(wire.len(), 2);
            let tokens = |i: usize| {
                wire[i]["params"]["mcpServers"][0]["headers"][0]["value"]
                    .as_str()
                    .unwrap()
            };
            assert!(tokens(0) != tokens(1));
            let mut prompt = command(Action::AutoPrompt {
                parts: vec![PromptPart::Text {
                    text: "next".into(),
                }],
                settings: PromptSettings::unchanged(),
            });
            prompt.address.session_id = child.session_id;
            let placed = send(prompt).await;
            let restored = frames();
            for frame in [&restored[1], &restored[2]] {
                assert_eq!(frame["params"]["_meta"]["codexRouter"]["startMode"], "auto");
                assert!(
                    frame["params"]["additionalDirectories"]
                        .as_array()
                        .is_some_and(|paths| paths
                            .iter()
                            .any(|path| path.as_str().is_some_and(|p| p.ends_with("/additional"))))
                );
            }
            assert!(
                restored[2]["params"]["mcpServers"][0]["headers"][0]["value"]
                    .as_str()
                    .is_some_and(|value| !value.is_empty() && value != tokens(0))
            );
            assert!(matches!(placed, Ending::Started { .. }), "{placed:?}");
            assert_eq!(
                frames()
                    .iter()
                    .filter(|f| f["method"] == "session/prompt")
                    .count(),
                1
            );
        }
        Scenario::Archive | Scenario::RefuseClose => {
            let socket =
                tokio::net::UnixListener::bind(capture_path.with_extension("sock")).unwrap();
            let close = send(command(Action::CloseSession));
            tokio::pin!(close);
            let peer = tokio::select! {
                result=&mut close=>panic!("answered before settlement: {result:?}"),
                arrived=socket.accept()=>arrived.unwrap().0
            };
            drop(peer);
            let closed = close.await;
            if matches!(scenario, Scenario::RefuseClose) {
                assert!(
                    matches!(
                        closed,
                        Ending::MayHaveHappened { .. } | Ending::Refused { .. }
                    ),
                    "{closed:?}"
                );
                assert!(directory.locate(&session_id).await.is_some());
                supervisor.shutdown().await.unwrap();
                let _ = mac.system.close().await;
                return;
            }
            assert!(matches!(closed, Ending::Closed { .. }), "{closed:?}");
            assert!(directory.locate(&session_id).await.is_some());
            let request = command(Action::ArchiveSession);
            let archived = send(request.clone()).await;
            assert!(matches!(archived, Ending::Archived { .. }), "{archived:?}");
            assert!(directory.locate(&session_id).await.is_none());
            let archived_entry = directory.history(&session_id).await.unwrap();
            assert_eq!(archived_entry.log_key, key);
            assert_eq!(archived_entry.attachment_generation, generation);
            assert_eq!(send(request.clone()).await, archived);
            assert!(matches!(
                send(command(Action::CompactSession)).await,
                Ending::Refused {
                    reason: Reason::SessionEnded,
                    ..
                }
            ));
            let status = service
                .query_request_status(
                    &driver,
                    switchboard_session_calls::RequestStatusRequest {
                        address: request.address,
                        request_id: request.request_id,
                        read_version: ReadContractVersion::FIRST,
                    },
                )
                .await;
            assert!(matches!(
                status,
                switchboard_session_calls::RequestStatusResponse::Answered {
                    outcome: switchboard_session_calls::RequestStatusOutcome::Archived { .. },
                    ..
                }
            ));
        }
        Scenario::Side => {
            let request = command(Action::SideChat {
                question: "private question".into(),
                side_chat_id: None,
            });
            Box::pin(daily_driver_fixture::native_side_refusal(
                &supervisor,
                &directory,
                &writer,
                &service,
                &driver,
                request.clone(),
            ))
            .await;
            assert_eq!(frames().len(), 1);
            let answer = send(request.clone()).await;
            assert_eq!(send(request).await, answer);
            let Ending::SideChatAnswered {
                side_chat_id,
                answer_markdown,
                ..
            } = answer
            else {
                panic!("{answer:?}")
            };
            assert_eq!(answer_markdown, "Private reply");
            let side_frames = frames();
            let options = &side_frames[1]["params"]["_meta"]["claudeCode"]["options"];
            assert_eq!(options["persistSession"], false);
            assert_eq!(options["tools"], json!([]));
            assert_eq!(options["allowDangerouslySkipPermissions"], false);
            assert_eq!(options["strictMcpConfig"], true);
            assert!(
                frames()[1]["params"]["mcpServers"]
                    .as_array()
                    .is_none_or(Vec::is_empty)
            );
            assert!(
                directory
                    .locate(&"private-session".parse().unwrap())
                    .await
                    .is_none()
            );
            assert!(matches!(
                send(command(Action::CloseSideChat { side_chat_id })).await,
                Ending::SideChatClosed { .. }
            ));
            assert_eq!(
                store
                    .lock()
                    .await
                    .list_sessions(&binding.endpoint)
                    .await
                    .unwrap()
                    .len(),
                1
            );
        }
    }
    assert!(!capture_path.with_extension("error").exists());
    supervisor.shutdown().await.unwrap();
    let _ = mac.system.close().await;
}
