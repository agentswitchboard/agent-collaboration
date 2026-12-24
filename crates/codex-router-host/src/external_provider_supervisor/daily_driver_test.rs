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
use collaboration_contracts::DeliveryFuture;
use collaboration_protocol::{ProviderIdentity, RouterAccess, SessionRef};
use collaboration_service::SessionMcpTokenRegistry;
use router_clock::ManualClock;
use serde_json::json;
use std::sync::Arc;
use switchboard_message_system::test_support::EPOCH;
use switchboard_session_calls::{
    CommandAction as Action, CommandEnding as Ending, CommandRefusalCode as Reason, CommandRequest,
    CommandResponse, PromptPart, PromptSettings, ReadContractVersion,
};
use switchboard_session_command_service::{
    CommandLimits, CommandServiceParts, SessionCommandService, turn_end_channel,
};
use switchboard_session_events::SessionLogWriter;
use switchboard_session_ports::{
    SessionCommandPort, TicketAuthorityFloors,
    test_support::{drive_grant, fixture_feed_epoch, workspace_ticket_reader},
};
use switchboard_session_read_service::{ReadSessionDirectory, RevocationGate};
use switchboard_session_registration::{LiveSessions, StoredSessionReadDirectory};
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

#[path = "daily_scenarios.rs"]
mod scenarios;
use scenarios::Scenario;
#[path = "daily_driver_fixture.rs"]
mod daily_driver_fixture;
#[path = "daily_fault_cases.rs"]
mod faults;
#[path = "daily_managed_restart.rs"]
mod managed;
#[path = "daily_settlement_cases.rs"]
mod settlement;
#[path = "daily_side_cases.rs"]
mod side_cases;
use daily_driver_fixture::{reattach_at_seven, script};
#[tokio::test]
async fn timed_out_saved_fork_is_given_up_before_agent_discard() {
    Box::pin(run(Scenario::LateFork)).await
}
#[tokio::test]
async fn archive_reopens_after_erasure_and_retries_without_a_second_end() {
    Box::pin(run(Scenario::InterruptedArchive)).await
}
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
    let (mut central, enrolled, mac) = daily_driver_fixture::enroll(&clock).await;
    let host_root = collaboration_central_tokio::test_support::socket_root().expect("host root");
    let capture_path = host_root.path().join("a.jsonl");
    let binding = claude_binding(
        "019c0000-0000-7000-8000-00000000a001",
        "019c0000-0000-7000-8000-00000000a002",
    );
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&host_root.path().join("provider.sqlite"))
            .await
            .expect("provider store"),
    ));
    let steps = Arc::new(settlement::ForkSteps::default());
    let writer = steps
        .writer(host_root.path(), clock.clone(), scenario)
        .await;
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
    let boot = managed::Boot {
        path: &capture_path,
        binding: &binding,
        machine: enrolled.address.machine_id.clone(),
        store: store.clone(),
        hub: hub.clone(),
        clock: clock.clone(),
        server: &mcp_session_url,
    };
    let mcp_tokens = Arc::new(SessionMcpTokenRegistry::new());
    let mut supervisor = boot.start(scenario, false, mcp_tokens.clone()).await;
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
    let workspace_id: collaboration_protocol::WorkspaceId =
        SESSION_WORKSPACE.parse().expect("workspace id");
    let parent_session = daily_driver_fixture::create_parent(
        &supervisor,
        binding.endpoint.clone(),
        host_root.path(),
        &operator,
        &workspace_id,
    )
    .await;
    if matches!(scenario, Scenario::ManagedFork | Scenario::ManagedCompact) {
        supervisor.shutdown().await.unwrap();
        drop(supervisor);
        let reopened = ProviderOperationStore::open(&host_root.path().join("provider.sqlite"))
            .await
            .unwrap();
        std::mem::replace(&mut *store.lock().await, reopened)
            .close()
            .await
            .unwrap();
        supervisor = boot.start(scenario, true, mcp_tokens.clone()).await;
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
        let mut changes = store.lock().await.subscribe_read_scope_changes();
        while store
            .lock()
            .await
            .session_record(&parent_session)
            .await
            .unwrap()
            .is_none()
        {
            changes.changed().await.unwrap();
        }
    }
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
        central: adapter.clone(),
        clock: clock.clone(),
        machine_id: machine_id.clone(),
        router_run_id: "019abcde-f001-7a23-8b45-6789abcdef22".parse().unwrap(),
        limits: CommandLimits::default(),
        steps: steps.clone(),
    });
    let generation = if matches!(scenario, Scenario::Archive | Scenario::InterruptedArchive) {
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
        read_version: ReadContractVersion::SERVED,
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
    let frames = || daily_driver_fixture::frames(&capture_path);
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
                Some(child.central_session_id.clone())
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
            faults::check_child(
                &central,
                &child.central_session_id,
                &mcp_tokens,
                &capture_path,
                None,
            )
            .await;
            daily_driver_fixture::prompt_fork(
                &capture_path,
                &service,
                &driver,
                command(Action::AutoPrompt {
                    parts: vec![PromptPart::Text {
                        text: "next".into(),
                    }],
                    settings: PromptSettings::unchanged(),
                }),
                child.session_id,
            )
            .await;
            faults::check_child(
                &central,
                &child.central_session_id,
                &mcp_tokens,
                &capture_path,
                Some(&child_record.target),
            )
            .await;
            faults::pinned_parent(&supervisor, &directory, &session_id).await;
        }
        Scenario::Archive | Scenario::InterruptedArchive | Scenario::RefuseClose => {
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
                        Ending::Refused {
                            reason: Reason::CloseRefused,
                            ..
                        }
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
            if matches!(scenario, Scenario::InterruptedArchive) {
                let slot = supervisor.registration_slot();
                let registrar = slot.get().unwrap();
                let (deleted, _release) = registrar.hold_after_credential_delete_for_test();
                tokio::select! {
                    result = send(request.clone()) => panic!("archive returned before the cut: {result:?}"),
                    arrived = deleted => arrived.unwrap(),
                }
                supervisor.shutdown().await.unwrap();
                daily_driver_fixture::reopen_after_erasure(
                    host_root.path(),
                    &store,
                    &credentials,
                    &parent_session,
                    &parent_central_id,
                )
                .await;
                let restarted = switchboard_session_registration::ProviderSessionRegistration::new(
                    mac.system.central_calls(),
                    custody,
                    store.clone(),
                    credentials.clone(),
                    clock.clone(),
                    None,
                );
                daily_driver_fixture::recover_archive(
                    &restarted,
                    mac.system.status(),
                    &parent_session,
                )
                .await;
                assert!(matches!(
                    store
                        .lock()
                        .await
                        .provider_registration_state(&parent_session)
                        .await
                        .unwrap(),
                    Some(ProviderRegistrationState::Ended { .. })
                ));
                assert_eq!(
                    directory
                        .history(&session_id)
                        .await
                        .unwrap()
                        .attachment_generation
                        .get(),
                    7
                );
                let retry = send(request).await;
                assert!(matches!(retry, Ending::Archived { .. }), "{retry:?}");
                assert_eq!(registrar.end_calls_for_test(), 1);
                assert_eq!(restarted.end_calls_for_test(), 0);
                let _ = mac.system.close().await;
                return;
            }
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
                        read_version: ReadContractVersion::SERVED,
                    },
                )
                .await;
            assert!(matches!(
                status,
                switchboard_session_calls::RequestStatusResponse::Answered {
                    outcome: switchboard_session_calls::RequestStatusOutcome::OnRecord {
                        standing: switchboard_session_calls::RequestStanding::Ended,
                        refusal: None,
                        ..
                    },
                    ..
                }
            ));
        }
        Scenario::Side => {
            let socket =
                tokio::net::UnixListener::bind(capture_path.with_extension("sock")).unwrap();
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
            drop(socket.accept().await.unwrap());
            assert_eq!(frames().last().unwrap()["method"], "session/close");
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
        _ => {
            let mut case = faults::Case {
                steps: &steps,
                adapter: &adapter,
                central: &mut central,
                mac: &mac,
                clock: &clock,
                store: &store,
                credentials: &credentials,
                parent: &parent_session,
                directory: &directory,
                path: &capture_path,
                supervisor: &supervisor,
                service: &service,
                writer: &writer,
                driver: &driver,
                key: &key,
                command: &command,
            };
            Box::pin(case.check(scenario)).await;
        }
    }
    assert!(!capture_path.with_extension("error").exists());
    supervisor.shutdown().await.unwrap();
    let _ = mac.system.close().await;
}
