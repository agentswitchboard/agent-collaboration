//! Start and show report the requested mode, the agent's actual mode and why
//! they differ (D1 R3), through the supervisor and a scripted Claude agent.

#[tokio::test]
async fn managed_start_through_conversation_entry_refuses_before_operation_admission() {
    use std::{os::unix::fs::DirBuilderExt as _, sync::Arc};

    use collaboration_protocol::{
        ConversationCreateRequest, ConversationOperationFailureKind, OperationId,
        ProviderOperationEffect, ProviderRequestedPolicy, ProviderRequestedSettings, RouterAccess,
    };
    use collaboration_service::{
        ApplicationFixture, collaboration_application::ConversationFailure,
    };
    use switchboard_message_system::{
        CloseReport, MessageRoots, MessageSystem, MessageSystemEvents, MessageSystemStatus,
        test_support::{KnownRecipient, RecordCustody},
    };
    use switchboard_session_store::ProviderOperationStore;
    use tokio::sync::{Mutex, mpsc};

    let root = tempfile::tempdir().unwrap();
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let provider = crate::ExternalProviderRuntime::initialize(
        crate::external_provider_runtime::acp_scripted_fixture::launch_fixture_agent(
            "permission-mode-agent.ts",
            vec![
                root.path().join("provider.json").display().to_string(),
                "claude".to_owned(),
                "grants-directories".to_owned(),
            ],
        ),
        Arc::new(acp_provider_adapters::ClaudeAcpBehavior::new(
            acp_provider_adapters::ClaudeSkillSource::Annotated,
        )),
        clock.clone(),
    )
    .await
    .unwrap();
    let binding = super::super::tests::binding();
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&root.path().join("provider.sqlite"))
            .await
            .unwrap(),
    ));
    let supervisor = Arc::new(
        crate::ExternalProviderSupervisor::new(
            vec![provider.into_binding(binding.clone())],
            store.clone(),
            clock.clone(),
        )
        .unwrap(),
    );
    let (events, _received) = mpsc::unbounded_channel();
    let state = root.path().join("machine");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&state)
        .unwrap();
    let system = MessageSystem::start(
        MessageRoots::new(state, root.path().join("secrets")),
        clock.clone(),
        Arc::new(KnownRecipient("fixture-caller".parse().unwrap())),
        MessageSystemEvents::new(Arc::new(RecordCustody(events))),
    );
    assert_eq!(
        system
            .status()
            .wait_for(|sample| sample.status != MessageSystemStatus::Starting)
            .await
            .unwrap()
            .status,
        MessageSystemStatus::NotEnrolled,
    );
    supervisor.require_central_start_authority(system.central_calls());
    let application = ApplicationFixture::new(
        &String::from(binding.endpoint.service_id.clone()),
        &String::from(binding.generation.service_epoch),
    )
    .unwrap()
    .with_clock(clock)
    .with_provider_conversation_backend(supervisor.clone())
    .build();
    let actor = super::super::tests::requester();
    let operation_id = OperationId::generate();

    let refusal = application
        .conversations()
        .conversation_create(ConversationCreateRequest {
            operation_id: operation_id.clone(),
            endpoint: binding.endpoint.clone(),
            generation: None,
            working_directory: root.path().display().to_string().try_into().unwrap(),
            created_by: actor.clone().into(),
            approver: actor.into(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            settings: Some(ProviderRequestedSettings {
                mode: Some("plan".to_owned()),
                ..Default::default()
            }),
            work_roots: Vec::new(),
        })
        .await;
    let Err(ConversationFailure::Operation(refusal)) = refusal else {
        panic!("expected a Host start refusal")
    };
    assert_eq!(refusal.kind, ConversationOperationFailureKind::Unavailable);
    assert_eq!(refusal.effect, ProviderOperationEffect::None);
    assert!(String::from(refusal.message).contains("enroll this Mac"));
    assert!(
        store
            .lock()
            .await
            .inspect(&operation_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        !root.path().join("provider.json").exists(),
        "the scripted agent saw no session/new"
    );
    supervisor.shutdown().await.unwrap();
    assert_eq!(system.close().await, CloseReport::Closed);
}

/// Oracle: R3 — start and show give the requested mode, the agent's actual
/// mode and why they differ; Claude's auto stands in as acceptEdits.
#[tokio::test]
async fn start_and_show_report_requested_and_actual_mode_with_the_reason() {
    use crate::external_provider_supervisor::ExternalProviderSupervisor;
    use collaboration_contracts::ProviderConversationBackend;
    use collaboration_protocol::{
        ConversationCreateRequest, ConversationOperationSettlement,
        ConversationOperationWaitOutput, ConversationOperationWaitRequest, OperationId,
        PositiveSeconds, ProviderModeReason, ProviderRequestedPolicy, ProviderRequestedSettings,
        ProviderSessionInspectRequest, ProviderWorkingDirectory, RouterAccess,
    };

    let root = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(root.path()).unwrap();
    let project = base.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let runtime = crate::ExternalProviderRuntime::initialize(
        crate::external_provider_runtime::acp_scripted_fixture::launch_fixture_agent(
            "permission-mode-agent.ts",
            vec![
                base.join("receipt.json").display().to_string(),
                "claude".to_owned(),
                "grants-directories".to_owned(),
            ],
        ),
        std::sync::Arc::new(acp_provider_adapters::ClaudeAcpBehavior::new(
            acp_provider_adapters::ClaudeSkillSource::Annotated,
        )),
        clock.clone(),
    )
    .await
    .unwrap();
    let store =
        switchboard_session_store::ProviderOperationStore::open(&base.join("operations.sqlite"))
            .await
            .unwrap();
    let binding = crate::external_provider_supervisor::tests::binding();
    let requester = crate::external_provider_supervisor::tests::requester();
    let backend = ExternalProviderSupervisor::new_with_hub(
        vec![runtime.into_binding(binding.clone())],
        std::sync::Arc::new(tokio::sync::Mutex::new(store)),
        None,
        Some(crate::provider_session_scratch::provider_scratch_preparer(
            base.join("scratch"),
            clock.clone(),
        )),
        clock,
    )
    .unwrap();
    for (requested, actual, reason) in [
        (Some("auto"), "auto", None::<ProviderModeReason>),
        (Some("plan"), "plan", None),
    ] {
        let operation_id = OperationId::generate();
        backend
            .create(ConversationCreateRequest {
                work_roots: Vec::new(),
                settings: requested.map(|mode: &str| ProviderRequestedSettings {
                    mode: Some(mode.to_owned()),
                    ..ProviderRequestedSettings::default()
                }),
                operation_id: operation_id.clone(),
                endpoint: binding.endpoint.clone(),
                generation: None,
                working_directory: ProviderWorkingDirectory::try_from(
                    project.display().to_string(),
                )
                .unwrap(),
                created_by: requester.clone().into(),
                approver: requester.clone().into(),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WorkspaceWrite,
                },
            })
            .await
            .unwrap();
        let settled = backend
            .wait(ConversationOperationWaitRequest {
                operation_id,
                timeout_seconds: PositiveSeconds::try_from(30).unwrap(),
            })
            .await
            .unwrap();
        let ConversationOperationWaitOutput::Available {
            settlement:
                ConversationOperationSettlement::Created {
                    target,
                    effective_settings,
                },
        } = settled.output
        else {
            panic!("{:?}", settled.output);
        };
        assert_eq!(effective_settings.mode.as_deref(), Some(actual));
        assert_eq!(effective_settings.requested_mode.as_deref(), requested);
        assert_eq!(effective_settings.mode_reason, reason);
        let shown = backend
            .inspect_session(ProviderSessionInspectRequest {
                target: target.clone(),
            })
            .await
            .unwrap();
        assert_eq!(
            shown
                .settings_catalog
                .and_then(|catalog| catalog.current_mode)
                .as_deref(),
            Some(actual)
        );
        assert_eq!(shown.requested_mode.as_deref(), requested);
        assert_eq!(shown.mode_reason, reason);
    }
    backend.shutdown().await.unwrap();
}
