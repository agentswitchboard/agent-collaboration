use super::*;
use crate::ExternalProviderStartup;
use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::{
    ConversationCreateRequest, ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, EndpointRef, OperationId, PositiveSeconds,
    ProviderRequestedPolicy, ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess,
};
use session_event_model::{InputId, PromptContent, ProviderSubmission};
use std::{os::unix::fs::PermissionsExt as _, sync::Arc, time::Duration};
use tokio::sync::oneshot;
use tokio_util::task::TaskTracker;

#[tokio::test]
async fn shutdown_drains_the_published_prompt_task_before_closing_the_store() {
    let PausedQueueSettlement {
        runtime,
        tasks,
        release_task,
        _root,
        ..
    } = pause_retired_queue_settlement().await;

    let shutdown = runtime.shutdown();
    tokio::pin!(shutdown);
    tokio::select! {
        biased;
        stopped = &mut shutdown => panic!("Host stopped with the operation task held: {stopped:?}"),
        () = wait_for_drain(&tasks) => {}
    }
    release_task.send(()).expect("release the settlement task");
    shutdown
        .await
        .expect("Host closes its store after the task exits");
}

#[tokio::test]
async fn shutdown_bounds_the_published_prompt_task_drain_on_the_router_clock() {
    let PausedQueueSettlement {
        runtime,
        tasks,
        release_task,
        clock,
        _root,
    } = pause_retired_queue_settlement().await;

    let shutdown = runtime.shutdown();
    tokio::pin!(shutdown);
    tokio::select! {
        biased;
        stopped = &mut shutdown => panic!("Host stopped with the operation task held: {stopped:?}"),
        () = wait_for_drain(&tasks) => {}
    }
    clock
        .advance(Duration::from_secs(10))
        .expect("reach the operation drain deadline");
    let error = shutdown
        .await
        .expect_err("the settlement task is still held");
    release_task.send(()).expect("release the settlement task");
    assert_eq!(
        error.to_string(),
        "external provider operation drain timed out"
    );
}

async fn wait_for_drain(tasks: &TaskTracker) {
    while !tasks.is_closed() {
        tokio::task::yield_now().await;
    }
}

struct PausedQueueSettlement {
    runtime: CollaborationRuntime,
    tasks: TaskTracker,
    release_task: oneshot::Sender<()>,
    clock: Arc<router_clock::ManualClock>,
    _root: tempfile::TempDir,
}

async fn pause_retired_queue_settlement() -> PausedQueueSettlement {
    let (runtime, clock, root) = start_cursor_host().await;
    let receipt = root.path().join("wire.json");
    let supervisor = runtime
        .external_provider_supervisor
        .as_deref()
        .expect("provider supervisor");
    let route = runtime
        .provider_delivery_route
        .as_deref()
        .expect("provider delivery route");
    let actor: collaboration_protocol::ProviderIdentity =
        serde_json::from_value(serde_json::json!({"humanId":"fixture-owner"}))
            .expect("provider actor");
    let endpoint = EndpointRef {
        service_id: runtime.service_id.clone(),
        endpoint_id: EndpointId::try_from("cursor-local".to_owned()).expect("provider endpoint"),
    };
    let create = OperationId::generate();
    supervisor
        .create(ConversationCreateRequest {
            session_kind: None,
            operation_id: create.clone(),
            endpoint,
            generation: None,
            working_directory: ProviderWorkingDirectory::try_from(
                root.path().display().to_string(),
            )
            .expect("working directory"),
            created_by: actor.clone(),
            approver: actor.clone(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            settings: Some(ProviderRequestedSettings {
                mode: Some("auto".to_owned()),
                ..Default::default()
            }),
            work_roots: Vec::new(),

            target_machine_id: None,
            full_access_approval_id: None,
        })
        .await
        .expect("create admitted");
    let created = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: create,
            timeout_seconds: PositiveSeconds::try_from(10).expect("wait budget"),
        })
        .await
        .expect("create settles");
    let ConversationOperationWaitOutput::Available {
        settlement: ConversationOperationSettlement::Created { target, .. },
    } = created.output
    else {
        panic!("provider session was not created: {created:?}");
    };
    let submission = |text: &str| {
        ProviderSubmission::plain(vec![
            PromptContent::text(text.to_owned()).expect("prompt text"),
        ])
    };
    let first = route
        .prompt_contents(
            target.clone(),
            actor.clone(),
            InputId::generate(),
            submission("first"),
        )
        .await
        .expect("first prompt admitted");
    let before_queue = supervisor.live_operation_ids();
    assert!(before_queue.contains(&first.operation.operation_id));
    route
        .queue_contents(target, actor, submission("second"))
        .await
        .expect("second prompt queued");
    let after_queue = supervisor.live_operation_ids();
    let mut added = after_queue.difference(&before_queue);
    let queued = added.next().expect("one queued operation").clone();
    assert!(added.next().is_none(), "only the second input was added");
    let (published, release_task) = supervisor.pause_after_result_publication(queued.clone());

    node_test_fixture::release_fixture(&receipt, ".stop")
        .expect("retire provider while the prompt waits");
    published
        .await
        .expect("queued prompt task published its terminal result");
    let unsent = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: queued,
            timeout_seconds: PositiveSeconds::try_from(10).expect("wait budget"),
        })
        .await
        .expect_err("queued prompt was not sent");
    assert_eq!(
        unsent.effect,
        collaboration_protocol::ProviderOperationEffect::None
    );
    let tasks = supervisor.tracked_operation_tasks_for_test();
    PausedQueueSettlement {
        runtime,
        tasks,
        release_task,
        clock,
        _root: root,
    }
}

async fn start_cursor_host() -> (
    CollaborationRuntime,
    Arc<router_clock::ManualClock>,
    tempfile::TempDir,
) {
    let root = tempfile::tempdir().expect("private runtime root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private root");
    let receipt = root.path().join("wire.json");
    let binding = ExternalProviderLaunchBinding::cursor(
        node_test_fixture::node_executable().expect("Node"),
        vec![
            node_test_fixture::fixture_program("cursor-settings-agent.ts")
                .display()
                .to_string(),
            "reactive".to_owned(),
            receipt.display().to_string(),
            "hold-first-prompt-open".to_owned(),
            "exit-on-stop-file".to_owned(),
        ],
    )
    .expect("fixture binding");
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let runtime = Box::pin(
        CollaborationRuntime::start_with_optional_router_proxy_endpoint(
            None,
            CollaborationRuntimeInputs {
                mcp_stdio_bridge: None,
                directory: root.path().to_owned(),
                codex_home: root.path().to_owned(),
                backend_socket: root.path().join("backend.sock"),
                mcp_bind: "127.0.0.1:0".parse().expect("loopback"),
                native_schema: None,
                peer_registry_directory: None,
                remote_control_server_name: None,
                owner_human_id: Some(
                    message_board::HumanId::try_from("fixture-owner".to_owned()).expect("owner"),
                ),
            },
            vec![ExternalProviderStartup::Launch(Box::new(binding))],
            Arc::new(collaboration_mcp::FixedRouterExecutableRelation(
                RouterExecutableRelation::Match,
            )),
            None,
            None,
            clock.clone(),
            None,
            None,
            false,
            super::startup_composition::runtime_start_entrypoints::runtime_test_own_program_policy(
            ),
            &CancellationToken::new(),
        ),
    )
    .await
    .expect("Host starts");
    (runtime, clock, root)
}

struct NoReadRequests;
impl switchboard_session_read_service::ReadSessionDirectory for NoReadRequests {
    fn archived<'a>(
        &'a self,
        _: &'a workspace_ids::SessionId,
    ) -> switchboard_session_read_service::DirectoryLookup<
        'a,
        switchboard_session_read_service::SessionDirectoryEntry,
    > {
        Box::pin(async { None })
    }
    fn locate<'a>(
        &'a self,
        _: &'a workspace_ids::SessionId,
    ) -> switchboard_session_read_service::DirectoryLookup<
        'a,
        switchboard_session_read_service::SessionDirectoryEntry,
    > {
        panic!("the output watcher does not serve client reads")
    }
    fn address_of<'a>(
        &'a self,
        _: &'a switchboard_session_log::SessionLogKey,
    ) -> switchboard_session_read_service::DirectoryLookup<
        'a,
        (
            workspace_ids::SessionId,
            workspace_ids::AttachmentGeneration,
        ),
    > {
        panic!("no search hit was requested")
    }
}

#[tokio::test]
async fn startup_binds_the_registered_scope_to_the_first_durable_header() {
    use switchboard_session_events::{
        DurablePublicationOutcome, DurablePublisher,
        owner_inbox::{
            HubHistoryAvailability, HubPublicationBaseline, HubPublicationFact, HubPublicationStamp,
        },
    };
    use switchboard_session_store_contracts::{
        ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
        ProviderSessionBinding, ProviderSessionRecord, StoredHarness, StoredSessionKind,
    };
    let (runtime, _, root) = start_cursor_host().await;
    {
        let hub = runtime
            .provider_test_hub
            .as_ref()
            .unwrap()
            .upgrade()
            .unwrap();
        let target = collaboration_protocol::SessionRef {
            endpoint: EndpointRef {
                service_id: runtime.service_id.clone(),
                endpoint_id: "cursor-local".to_owned().try_into().unwrap(),
            },
            session_id: "019abcde-f001-7a23-8b45-6789abcdef31"
                .to_owned()
                .try_into()
                .unwrap(),
        };
        let actor = collaboration_protocol::ProviderIdentity::try_human("owner".into()).unwrap();
        let attachment = ProviderRegistrationAttachment {
            machine_id: "019abcde-f001-7a23-8b45-6789abcdef20".parse().unwrap(),
            organization_id: "019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap(),
            enrollment_id: "019abcde-f001-7a23-8b45-6789abcdef22".parse().unwrap(),
            workspace_id: "019abcde-f001-7a23-8b45-6789abcdef23".parse().unwrap(),
        };
        let binding =
            ProviderSessionBinding::new("019abcde-f001-7a23-8b45-6789abcdef24".parse().unwrap());
        let record = ProviderSessionRecord {
            desired_state: Default::default(),
            target: target.clone(),
            working_directory: root.path().display().to_string().try_into().unwrap(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            approver: actor.clone(),
            created_by: actor,
            antigravity_account_id: None,
            updated_at_ms: 0,
            resume: Default::default(),
        };
        let launch = ProviderRegistrationLaunch {
            central_grant_origin: false,
            agent_program: StoredHarness::Cursor,
            session_kind: StoredSessionKind::Ordinary {},
            creator: ProviderRegistrationCreator::RouterOperator,
        };
        let mut store = runtime.provider_store.as_ref().unwrap().lock().await;
        store
            .record_provider_launch(&record, &attachment, &launch)
            .await
            .unwrap();
        store
            .save_provider_registration(&target, &attachment, &binding, 1)
            .await
            .unwrap();
        drop(store);
        let session = collaboration_protocol::ProviderIdentity::session_to_board(&target).unwrap();
        let (inbox, worker) = hub.owner_inbox(session.clone(), std::num::NonZeroUsize::MIN);
        let incarnation = uuid::Uuid::from_u128(0x019abcde_f001_7a23_8b45_6789abcdef25);
        inbox.install_incarnation(None, incarnation).unwrap();
        let stop = tokio_util::sync::CancellationToken::new();
        let task = tokio::spawn(worker.unwrap().run(stop.clone()));
        let publisher = DurablePublisher::for_hub_session(&hub, &session, inbox);
        let stamp = |sequence| HubPublicationStamp {
            incarnation,
            sequence,
        };
        let baseline = HubPublicationBaseline {
            state: session_event_model::SessionState::Idle,
            turn_running: false,
            active_turn_id: None,
            capabilities: None,
            settings: None,
            skills: session_event_model::SkillView::Unknown,
            history: HubHistoryAvailability::Available,
        };
        assert_eq!(
            publisher.publish_rebase(stamp(1), baseline).await,
            DurablePublicationOutcome::Shown
        );
        let started = HubPublicationFact::Event(session_event_model::SessionEvent::TurnStarted {
            turn_id: "first".into(),
            input_id: InputId::new("input").unwrap(),
        });
        assert_eq!(
            publisher.publish_commit(stamp(2), vec![started], 0).await,
            DurablePublicationOutcome::Shown
        );
        let header = hub
            .session_log()
            .unwrap()
            .head(publisher.session_key())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(header.central_session_id, Some(binding.central_session_id));
        assert_eq!(header.workspace_id, Some(attachment.workspace_id));
        stop.cancel();
        task.await.unwrap();
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn shutdown_releases_the_live_attachment_and_agent_output_watch() {
    use collaboration_contracts::SessionEventHub as _;
    use session_command_composition::{CommandInputs, CommandProviders, compose_session_commands};
    let (mut runtime, clock, _root) = start_cursor_host().await;
    let mut attachment = {
        let hub = runtime
            .provider_test_hub
            .as_ref()
            .unwrap()
            .upgrade()
            .unwrap();
        let store = runtime.provider_store.clone().unwrap();
        let session: message_board::SessionRef = serde_json::from_value(serde_json::json!({
            "endpoint": {"serviceId": runtime.service_id, "endpointId": "cursor-local"},
            "sessionId": "shutdown-watch"
        }))
        .unwrap();
        hub.publish(
            session.clone(),
            session_event_model::SessionEvent::StateChanged {
                state: session_event_model::SessionState::Running,
            },
        )
        .await
        .unwrap();
        let events = collaboration_service::JoinedSessionEventHub::new(
            hub.clone(),
            Arc::new(switchboard_session_store::SharedSessionStore::new(
                store.clone(),
            )),
        );
        let attachment = events.attach(session.clone()).await.unwrap();
        assert!(!attachment.snapshot.is_empty());
        assert!(runtime.session_commands.is_none());
        let commands = compose_session_commands(CommandInputs {
            providers: CommandProviders {
                accounts: None,
                supervisor: runtime.external_provider_supervisor.clone().unwrap(),
                hub: hub.clone(),
                delivery: runtime.provider_delivery_route.clone().unwrap(),
                store,
            },
            writer: hub.session_log().unwrap().clone(),
            directory: Arc::new(NoReadRequests),
            gate: Arc::new(switchboard_session_read_service::RevocationGate::new(
                clock.clone(),
            )),
            machine_id: "019abcde-f001-7a23-8b45-6789abcdef20".parse().unwrap(),
            router_run_id: "019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap(),
            local_owner: collaboration_protocol::ProviderIdentity::try_human("owner".into())
                .unwrap(),
            clock,
            shutdown: runtime.shutdown.clone(),
        });
        commands
            .watches
            .watch(&switchboard_session_events::session_log_key(&session));
        runtime.session_commands = Some(commands);
        while hub.typed_subscriber_count_for_test(&session).await == 0 {
            tokio::task::yield_now().await;
        }
        attachment
    };
    runtime.shutdown().await.unwrap();
    assert!(matches!(
        attachment.receiver.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Closed)
    ));
}

#[tokio::test]
async fn shutdown_refuses_to_close_while_another_store_owner_survives() {
    let (runtime, _, _root) = start_cursor_host().await;
    let extra = runtime.provider_store.clone().unwrap();
    let failure = runtime.shutdown().await.unwrap_err();
    assert_eq!(
        failure.to_string(),
        "provider operation storage still owned after listener shutdown"
    );
    drop(extra);
}
